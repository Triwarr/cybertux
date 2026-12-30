//! What comes back from work in the background.

use super::*;

impl CyberTuxApp {
    pub(super) fn event(&mut self, ev: Event) {
        match ev {
            Event::SecretFound { gen, bm, login } => {
                if gen == self.conn_gen {
                    self.connect_or_ask(bm, login);
                }
            }
            Event::EditorSecret { id, secret } => {
                if let Some(d) = self.bm_editor.as_mut().filter(|d| d.bm.id == id && d.looking) {
                    d.looking = false;
                    d.had = !secret.is_empty();
                    if d.password.is_empty() {
                        d.password = secret;
                    }
                }
            }
            Event::Tell(msg, true) => self.error = Some((msg, false)),
            Event::Tell(msg, false) => self.say(msg),
            Event::Update(id, news) => self.update_news(id, news),
            Event::Changelog(id, r) => self.got_changelog(id, r),
            Event::Exists(q) => self.exists_asked(q),
            Event::Connected { gen, bm, remote, start, login } => {
                if gen != self.conn_gen {
                    // Cancelled in the meantime.
                    self.rt.spawn(async move { remote.hang_up().await });
                    return;
                }
                self.connecting = None;
                let id = self.add_history(&bm);
                self.note_login(&bm, id, &login);
                self.leave_server();
                self.end_search();
                self.servers.push((Arc::downgrade(&remote), bm.clone()));
                self.go_on_with(&remote, &bm);
                self.go_on_editing(&remote, &bm);
                // What earlier uploads left there, for example after a crash.
                let r = remote.clone();
                self.rt.spawn(async move { r.clean_leftovers().await });
                let old = self.session.replace(Session {
                    bm,
                    remote,
                    cwd: start.clone(),
                    entries: vec![],
                    loading: true,
                    opening: None,
                    failed: None,
                    back: vec![],
                    fwd: vec![],
                    selected: Arc::default(),
                    anchor: None,
                    cursor: None,
                    select_next: vec![],
                    list_gen: 0,
                    nav_undo: None,
                    search: None,
                });
                if let Some(old) = old {
                    self.hang_up(&old.remote);
                }
                self.version += 1;
                self.local_active &= self.behind;
                self.view = View::Browser;
                self.filter.clear();
                self.list(start, vec![]);
            }
            Event::ConnectFailed { gen, bm, login, error, why } => {
                if gen != self.conn_gen {
                    return;
                }
                self.connecting = None;
                self.status = "Connection failed".into();
                if matches!(why, Refusal::Other) {
                    self.leftovers_wait(&bm);
                    self.kept_wait(&bm);
                }
                let passphrase = matches!(why, Refusal::Passphrase);
                // Asking for a password doesn't help when a key was refused.
                let auto = bm.protocol == Protocol::Sftp && bm.ssh_auth == SshAuth::Auto;
                let with_password = Self::needs_prompt(&bm) || auto || login.secret.is_some() && bm.protocol != Protocol::Sftp;
                let first = auto && login.secret.is_none();
                match why {
                    Refusal::HostKey(issue) => {
                        self.ctx.data_mut(|d| d.remove::<bool>(dialogs::sure_id()));
                        self.status = "Verify the server's host key".into();
                        self.host_prompt = Some((issue, bm, login));
                    }
                    Refusal::Certificate(issue) => {
                        self.ctx.data_mut(|d| d.remove::<bool>(dialogs::sure_id()));
                        self.status = "Check the server's certificate".into();
                        self.cert_prompt = Some((issue, bm, login));
                    }
                    Refusal::Extra(n) => {
                        self.status = "Another password is needed".into();
                        let message = n.to_string();
                        self.pw_prompt = Some(PwPrompt { message, passphrase: false, bm, secret: String::new(), focused: false, extra: Some(n.what), save_extra: false, login: Some(login) });
                    }
                    Refusal::Login | Refusal::Passphrase if passphrase || with_password => {
                        for (id, _) in self.same_login(&bm) {
                            self.session_secrets.remove(&id);
                        }
                        let message = if passphrase { error.text } else if first { format!("Login to {} with username and password", bm.display_name()) } else { {
                            let why = first_line(&error.text);
                            match why.strip_prefix("Authentication failed") {
                                Some(rest) => format!("Login failed{rest}"),
                                None => format!("Login failed: {why}"),
                            }
                        } };
                        self.pw_prompt = Some(PwPrompt { message, passphrase, bm, secret: String::new(), focused: false, extra: None, save_extra: false, login: None });
                    }
                    _ => self.error = Some((error.text, false)),
                }
            }
            Event::Listed { gen, dir, result } => {
                let Some(s) = &mut self.session else { return };
                if gen != s.list_gen {
                    return;
                }
                s.loading = false;
                s.opening = None;
                match result {
                    Ok(entries) => {
                        let changed = s.cwd != dir;
                        s.cwd = dir;
                        s.entries = entries;
                        s.failed = None;
                        self.version += 1;
                        if changed {
                            s.unselect();
                        } else if !s.selected.is_empty() && s.search.is_none() {
                            let paths: HashSet<&String> = s.entries.iter().map(|e| &e.path).collect();
                            let kept = s.selected.iter().filter(|p| paths.contains(p)).cloned().collect();
                            s.selected = Arc::new(kept);
                        }
                        let mut there: HashSet<String> = std::mem::take(&mut s.select_next).into_iter().collect();
                        if !there.is_empty() {
                            let paths: HashSet<&String> = s.entries.iter().map(|e| &e.path).collect();
                            there.retain(|p| paths.contains(p));
                        }
                        if !there.is_empty() {
                            s.unselect();
                            s.selected = Arc::new(there);
                            self.reveal = Some(usize::MAX); // the first selected one
                        }
                        s.nav_undo = None;
                        let shown = s.entries.iter().filter(|e| self.settings.show_hidden || !hidden_name(&e.name)).count();
                        // Leave a message about something that just finished for a moment.
                        if changed || self.said.is_none_or(|t| t.elapsed() > Duration::from_secs(4)) {
// With two panes each one has its own count.
                            self.status = if self.settings.local_pane { String::new() } else { format!("{shown} {}", if shown == 1 { "File" } else { "Files" }) };
                        }
                        self.future_listed();
                        self.hall_listed();
                    }
                    Err(e) => {
                        // Undo the back/forward change of a navigation that failed.
                        if let Some((back, fwd)) = s.nav_undo.take() {
                            (s.back, s.fwd) = (back, fwd);
                        }
                        s.select_next.clear();
                        // The folder we tried to open may have been deleted: re-read the
                        // current one so the list isn't stale.
                        let stale = s.cwd != dir;
                        if !stale {
                            s.failed = Some(first_line(&e.text));
                            if s.entries.is_empty() {
                                self.version += 1;
                            }
                        }
                        self.status = "Listing failed".into();
                        // Reading the current folder again may fail too: what was asked for
                        // is the thing to tell.
                        self.error.get_or_insert((format!("Cannot list {dir}: {}", e.text), e.lost));
                        if stale && !e.lost {
                            self.refresh();
                        }
                    }
                }
            }
            Event::AskDelete(remote, v) => self.delete_dlg = Some(About { remote, what: v }),
            Event::MovedHere(text, pairs) => {
                let name = pairs.first().map(|p| p.0.to_string_lossy().into_owned()).unwrap_or_default();
                self.note_told(text, String::new(), future::look::Kind::of(&name), false, Some(future::Undo::Moved(pairs)), None);
            }
            Event::Inside(m) => self.future_inside(m),
            Event::InsideHere(v) => self.hall.inside_here(v),
            Event::InsideThere(r, dir, i) => self.hall.inside_there(&r, dir, i),
            Event::FreeSpace(dir, n) => self.hall.free_space(dir, n),
            Event::Fresh(v) => self.future_fresh(v),
            Event::MoveDone { remote, result, moved, dest, from_clip } => {
                if !moved.is_empty() {
                    let mut pairs: Vec<(String, String)> = moved.iter().map(|p| (join_path(&dest, &file_name(p)), p.clone())).collect();
                    pairs.sort();
                    let what = if pairs.len() == 1 { file_name(&pairs[0].1) } else { plural(pairs.len(), "item") };
                    let to = if dest == "/" { "the top folder".to_string() } else { file_name(&dest) };
                    self.note_told(format!("{what} moved to {to}"), String::new(), future::look::Kind::of(&pairs[0].1), false, Some(future::Undo::Renamed { remote: remote.clone(), pairs }), None);
                }
                if self.moving.as_ref().is_some_and(|m| Arc::ptr_eq(m, &remote)) {
                    self.moving = None;
                }
                if from_clip {
                    // Keep only what wasn't moved, so a Paste can be retried. Something
                    // else may have been cut in the meantime.
                    if let Some(Clip::Remote { items, cut: true, remote: r, .. }) = &mut self.clipboard {
                        if Arc::ptr_eq(r, &remote) {
                            items.retain(|e| !moved.contains(&e.path));
                            if items.is_empty() {
                                self.clipboard = None;
                            }
                        }
                    }
                }
                self.op_ended(&remote, result);
            }
            Event::OpDone { remote, result, select, was, told } => {
                if let Some((text, undo)) = told {
                    // Some of it may have been deleted, also when not everything was.
                    if result.is_ok() || matches!(undo, future::Undo::Deleted { .. }) {
                        let kind = future::look::Kind::of(text.split(" deleted").next().unwrap_or(&text).split(" is now").next().unwrap_or(&text));
                        self.note_told(text, String::new(), kind, false, Some(undo), None);
                    }
                }
                if let Some(s) = self.session.as_mut().filter(|s| result.is_ok() && Arc::ptr_eq(&s.remote, &remote)) {
                    // Leave the selection alone if it was changed since.
                    if s.selected == was {
                        s.select_next = select;
                    }
                }
                self.busy_ops = self.busy_ops.saturating_sub(1);
                self.op_ended(&remote, result);
            }
            Event::ModeSet { id, mode } => {
                if let Some(i) = self.info_dlg.as_mut().filter(|i| i.id == id) {
                    i.applying = false;
                    i.entry.permissions = mode.or(i.entry.permissions);
                }
            }
            Event::TransferDone { remote, noun, result, skipped, changed, local, made, source, id } => {
                self.schedule_done(id, &result);
                let conflict = self.queue.items.iter().any(|t| t.id == id && t.changed_there().is_some());
                if let Some(t) = self.queue.items.iter().find(|t| t.id == id).cloned() {
                    self.told_transfer(&t);
                    if !t.for_opening() {
                        self.note_moved(&t);
                    }
                    self.edit_sent(&t);
                    self.look_failed(&t);
                }
                if changed.is_some() {
                    self.hall.changed_there(&remote);
                }
                if let Some(from) = source {
                    // Moved from another server: it has changed too.
                    self.hall.changed_there(&from);
                    match self.tab_with(&from) {
                        Some(i) => self.with_tab(i, |me| {
                            if me.session.as_ref().is_some_and(|s| !s.loading && s.search.is_none()) {
                                me.refresh();
                            }
                        }),
                        None => self.hang_up(&from),
                    }
                }
                if let Some(s) = self.session.as_mut().filter(|s| Arc::ptr_eq(&s.remote, &remote)) {
                    if let Some(dir) = &changed {
                        if s.cwd == *dir && !made.is_empty() && s.selected.is_empty() {
                            s.select_next = made;
                        }
                        // While a folder is being opened, its listing will be fresh anyway.
                        let inside = |a: &str, b: &str| a == b || a.starts_with(&format!("{}/", b.trim_end_matches('/')));
                        let shown = inside(dir, &s.cwd) || inside(&s.cwd, dir) || s.cwd == parent_path(dir);
                        if !s.loading && s.search.is_none() && shown {
                            self.refresh();
                        }
                    }
                } else {
                    self.hang_up(&remote);
                }
                if self.two_sides() && local.is_some_and(|d| d.starts_with(&self.local.dir) || self.local.dir.starts_with(&d)) {
                    self.local_refresh();
                }
                self.say(match result {
                    Status::Done if skipped => format!("{noun} skipped: it exists already"),
                    Status::Done => format!("{noun} complete"),
                    Status::Cancelled => format!("{noun} stopped"),
                    _ if conflict => "Not uploaded: the file changed on the server".into(),
                    _ => format!("{noun} failed – see Transfers"),
                });
            }
            Event::FetchEdit(f) => self.fetch_now(f),
            Event::EditReady(f, mtime) => self.edit_ready(f, mtime),
            Event::EditRenamed { local, path } => self.edit_renamed(local, path),
            Event::ScheduleLooked { id, look, result } => self.schedule_looked(id, look, result),
            Event::Looked { id, date, seen } => self.looked(id, date, seen),
            Event::SearchFound { id, items, folders } => {
                if let Some(f) = self.session.as_mut().and_then(|s| s.search.as_mut()).filter(|f| f.id == id) {
                    f.folders = folders;
                    if !items.is_empty() {
                        f.found.extend(items);
                        self.version += 1;
                    }
                }
            }
            Event::SearchDone { id, note, error } => {
                if let Some(f) = self.session.as_mut().and_then(|s| s.search.as_mut()).filter(|f| f.id == id) {
                    f.running = false;
                    f.note = note;
                    if let Some(e) = error {
                        self.error = Some((format!("The search could not be completed: {}", e.text), e.lost));
                    }
                }
            }
            Event::SizeDone { id, result } => {
                if let Some(i) = self.info_dlg.as_mut().filter(|i| i.id == id) {
                    i.calc = match result {
                        Ok(s) => Calc::Done(s),
                        Err(e) => Calc::Failed(e),
                    };
                }
            }
            Event::LocalListed { gen, dir, result } => self.local_listed(gen, dir, result),
            Event::LocalDone { result, select } => {
                match result {
                    Ok(msg) => self.status = msg,
                    Err(e) => self.error = Some((e, false)),
                }
                self.local.select_after = select;
                self.local_refresh();
            }
            Event::PlanReady { id, result } => self.plan_ready(id, result),
            Event::LocalPolled { gen, changed } => self.local_polled(gen, changed),
            Event::LocalPlaces(p) => self.local.places = Some(p),
            Event::PickedSyncDir(id, p) => self.picked_sync_dir(id, p),
            Event::WatchJob { id, items, reply } => self.watch_job(id, items, reply),
            Event::PickedUpload(remote, files, dir) => self.upload_to(remote, files, dir),
            Event::PickedDownloadDir(remote, dir, entries) => self.download_from(remote, entries, dir),
            Event::PickedDownloadFile(remote, to, e) => {
                let local_dir = to.parent().map(|p| p.to_path_buf()).unwrap_or_default();
                // The file dialog already asked about replacing an existing file.
                let job = Job::Download { remote: e.path.clone(), is_dir: false, local_dir, exact: Some(to), known: Some(e), numbered: false };
                let req = self.request(remote, job);
                self.queue.push(&self.rt, Request { overwrite: OverwriteMode::Overwrite, ..req });
                self.transfers_open |= self.settings.open_transfers;
            }
            Event::SignedUrl(r) => match r {
                Ok(url) => {
                    self.ctx.copy_text(url);
                    self.say("Link copied to the clipboard. Anyone who has it can download the file until it expires.".into());
                }
                Err(e) => self.error = Some((format!("Could not make a link: {}", e.text), e.lost)),
            },
            Event::PickedKey(p) => {
                let p = p.to_string_lossy().into_owned();
                let bm = if let Some(d) = &mut self.connect_dlg { Some(&mut d.bm) } else { self.bm_editor.as_mut().map(|d| &mut d.bm) };
                if let Some(bm) = bm {
                    if bm.protocol == Protocol::Gcs { bm.username = p } else { bm.key_path = p }
                }
            }
            Event::ImportFound(id, r) => self.import_found(id, r),
            Event::TakenOut(remote, items, dir, o) => self.taken_out(remote, items, dir, o),
            Event::PickedLocal(p) => self.local_go(p),
            Event::PickedEditor(p) => {
                self.settings.editor = p.to_string_lossy().into_owned();
                self.save_settings();
            }
            Event::PickedSettingsDir(p) => {
                self.settings.download_dir = p;
                self.save_settings();
            }
        }
    }
}
