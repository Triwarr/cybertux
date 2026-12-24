//! Connecting and logging in, and leaving a server again.

use super::*;

impl CyberTuxApp {
    pub(super) fn needs_prompt(bm: &Bookmark) -> bool {
        match bm.protocol {
            Protocol::Sftp => bm.ssh_auth == SshAuth::Password,
            Protocol::Gcs => false,
            // Any password will do.
            Protocol::Ftp | Protocol::Ftps => !matches!(bm.username.trim(), "" | "anonymous"),
            _ => !bm.username.trim().is_empty(),
        }
    }

    /// Bookmarks and history entries with exactly this login, whose password can be used, and
    /// whether it's kept in the system keyring.
    pub(super) fn same_login(&self, bm: &Bookmark) -> Vec<(Uuid, bool)> {
        let same = |b: &&Bookmark| {
            b.protocol == bm.protocol
                && b.host.trim().eq_ignore_ascii_case(bm.host.trim())
                && b.port == bm.port
                && b.username.trim() == bm.username.trim()
                && b.ssh_auth == bm.ssh_auth
                && b.key_path.trim() == bm.key_path.trim()
        };
        let all = || self.bookmarks.iter().chain(&self.history);
        let mut ids: Vec<(Uuid, bool)> = Vec::new();
        // Its own, unless that belongs to something that has been changed since.
        if all().filter(|b| b.id == bm.id).all(|b| same(&b)) {
            ids.push((bm.id, bm.save_secret));
        }
        ids.extend(all().filter(same).map(|b| (b.id, b.save_secret)).filter(|(id, _)| *id != bm.id));
        ids
    }

    /// Connect, in a tab of its own if this one is in use.
    pub(super) fn connect_to(&mut self, bm: Bookmark, typed_secret: Option<String>) {
        if let Err(e) = bm.validate() {
            self.error = Some((e, false));
            return;
        }
        if self.tab_in_use() {
            // Back to its files, when the user comes back to it.
            if self.session.is_some() {
                self.view = View::Browser;
            }
            self.new_tab();
        }
        self.start_connect(bm, typed_secret);
    }

    pub(super) fn start_connect(&mut self, mut bm: Bookmark, typed_secret: Option<String>) {
        if let Err(e) = bm.validate() {
            self.error = Some((e, false));
            return;
        }
        self.known_cert(&mut bm);
        let logins = self.same_login(&bm);
        let typed = typed_secret.filter(|s| !s.is_empty());
        // One that was used before under this same id has been put in the keyring already.
        let known = || logins.iter().find_map(|(id, _)| Some((self.session_secrets.get(id)?.clone(), *id == bm.id)));
        let (secret, kept_already) = typed.map(|s| (s, false)).or_else(known).map_or((None, false), |(s, k)| (Some(s), k));
        let of_use = Self::needs_prompt(&bm) || bm.protocol == Protocol::Sftp && matches!(bm.ssh_auth, SshAuth::PrivateKey | SshAuth::Auto) || bm.protocol == Protocol::Gcs;
        let kept: Vec<Uuid> = logins.into_iter().filter(|(_, kept)| *kept).map(|(id, _)| id).collect();
        if secret.is_some() || kept.is_empty() || !of_use {
            return self.connect_or_ask(bm, Login { secret, kept: kept_already, asked: false });
        }
        // The keyring may have to be unlocked first: don't wait for that here.
        self.conn_gen = self.new_id();
        let gen = self.conn_gen;
        self.connecting = Some(bm.display_name());
        self.status = "Looking up the password…".into();
        self.error = None;
        let send = self.send();
        std::thread::spawn(move || {
            let found = kept.into_iter().find_map(|id| Some((id, store::get_secret(id)?)));
            let login = match found {
                Some((id, s)) => Login { secret: Some(s), kept: id == bm.id, asked: false },
                None => Login::default(),
            };
            send(Event::SecretFound { gen, bm, login });
        });
    }

    /// Connect, or ask for the password if there is none.
    pub(super) fn connect_or_ask(&mut self, bm: Bookmark, login: Login) {
        if login.secret.is_none() && Self::needs_prompt(&bm) {
            self.connecting = None;
            self.status = String::new();
            self.pw_prompt = Some(PwPrompt {
                message: format!("Login to {} with username and password", bm.display_name()),
                bm,
                secret: String::new(),
                passphrase: false,
                focused: false,
                extra: None,
                save_extra: false,
                login: None,
            });
            return;
        }
        self.connect(bm, login, None);
    }

    pub(super) fn connect(&mut self, bm: Bookmark, login: Login, trusted: Option<PublicKey>) {
        self.conn_gen = self.new_id();
        let gen = self.conn_gen;
        self.connecting = Some(bm.display_name());
        self.status = format!("Opening {} connection to {}…", bm.protocol.short(), bm.display_name());
        self.error = None;
        let send = self.send();
        self.rt.spawn(async move {
            match Remote::connect(&bm, login.secret.clone(), trusted).await {
                Ok((r, start)) => send(Event::Connected { gen, bm, remote: Arc::new(r), start, login }),
                Err(e) => {
                    let why = Refusal::of(&e);
                    send(Event::ConnectFailed { gen, bm, login, error: e.into(), why })
                }
            }
        });
    }

    /// After logging in: remember what was used, as far as the user wants that.
    pub(super) fn note_login(&mut self, bm: &Bookmark, history: Uuid, login: &Login) {
        let mut kept_before = false;
        let known = self.bookmarks.iter_mut().find(|b| b.id == bm.id);
        let is_bookmark = known.is_some();
        if let Some(b) = known.filter(|b| login.asked && b.host == bm.host && b.protocol == bm.protocol) {
            // What was entered in the login window.
            kept_before = b.save_secret;
            if b.username != bm.username || b.save_secret != bm.save_secret {
                b.username = bm.username.clone();
                b.save_secret = bm.save_secret;
                self.save_bookmarks();
            }
        }
        let Some(secret) = &login.secret else { return };
        self.session_secrets.insert(bm.id, secret.clone());
        self.session_secrets.insert(history, secret.clone());
        let id = if is_bookmark { bm.id } else { history };
        if bm.save_secret && !login.kept {
            self.keep_secret(id, secret.clone());
        } else if !bm.save_secret && kept_before {
            std::thread::spawn(move || store::delete_secret(id));
        }
    }

    /// Another server is going to be shown, or none: close everything that asks something
    /// about this one, and end what the user was doing with its files.
    pub(super) fn leave_server(&mut self) {
        self.move_hover = None;
        self.drop_targets.clear();
        self.picked = Picked::default();
        if !self.behind {
            self.drag_items = None;
            egui::Popup::close_all(&self.ctx);
        }
        self.rename_dlg = None;
        self.create_dlg = None;
        self.goto_dlg = None;
        self.delete_dlg = None;
        self.close_info();
    }

    pub(super) fn close_info(&mut self) {
        if let Some(Calc::Running { cancel, .. }) = self.info_dlg.take().map(|i| i.calc) {
            cancel.store(true, Ordering::Relaxed);
        }
    }

    /// Close a connection that isn't shown anymore, when nothing uses it.
    pub(super) fn hang_up(&mut self, remote: &SharedRemote) {
        let same = |r: &SharedRemote| Arc::ptr_eq(r, remote);
        let from = |j: &Job| matches!(j, Job::Relay(r) if same(&r.from));
        let used = self.tab_with(remote).is_some()
            || self.queue.items.iter().any(|t| t.is_active() && (same(&t.remote) || from(&t.job)))
            || self.watches.iter().any(|w| same(&w.remote))
            || self.sync_dlg.as_ref().is_some_and(|d| same(d.remote()))
            || self.busy_ops > 0;
        if !used {
            let r = remote.clone();
            self.rt.spawn(async move { r.hang_up().await });
        }
    }

    pub(super) fn cancel_connecting(&mut self) {
        if self.connecting.take().is_some() {
            self.conn_gen = self.new_id();
            self.status = "Cancelled".into();
        }
    }

    pub(super) fn disconnect(&mut self) {
        self.cancel_connecting();
        self.end_search();
        if let Some(s) = self.session.take() {
            // Disconnecting also ends "keep up to date" for this server.
            for w in self.watches.iter().filter(|w| Arc::ptr_eq(&w.remote, &s.remote)) {
                w.stop.store(true, Ordering::Relaxed);
            }
            self.watches.retain(|w| !Arc::ptr_eq(&w.remote, &s.remote));
            if matches!(&self.clipboard, Some(Clip::Remote { remote, .. }) if Arc::ptr_eq(remote, &s.remote)) {
                self.clipboard = None;
            }
            self.hang_up(&s.remote);
        }
        self.leave_server();
        self.version += 1;
        self.view = View::Bookmarks;
        self.local_active &= self.behind;
        self.status = "Disconnected".into();
    }

    /// Returns the id of the entry.
    pub(super) fn add_history(&mut self, bm: &Bookmark) -> Uuid {
        // Another window may have added something.
        if let Some(h) = store::read_history() {
            self.history = h;
        }
        let before: Vec<Uuid> = self.history.iter().map(|h| h.id).collect();
        let same = |h: &Bookmark| h.protocol == bm.protocol && h.host == bm.host && h.port == bm.port && h.username == bm.username && h.path == bm.path;
        let id = self.history.iter().find(|h| same(h)).map(|h| h.id).filter(|id| self.bookmarks.iter().all(|b| b.id != *id)).unwrap_or_else(Uuid::new_v4);
        self.history.retain(|h| !same(h));
        self.history.insert(0, Bookmark { id, ..bm.clone() });
        self.history.truncate(30);
        let kept: HashSet<Uuid> = self.history.iter().map(|h| h.id).collect();
        self.forget_secrets(before.into_iter().filter(|id| !kept.contains(id)));
        let _ = store::save_history(&self.history);
        id
    }

    /// Remove saved passwords of connections that no longer exist anywhere (not a bookmark,
    /// not in history), so the keyring doesn't fill up with orphaned secrets.
    pub(super) fn forget_secrets(&mut self, ids: impl Iterator<Item = Uuid>) {
        // Another window may have added a bookmark that uses the same password.
        let saved: Vec<Bookmark> = store::read_bookmarks().into_iter().chain(store::read_history()).flatten().collect();
        let mut gone = Vec::new();
        for id in ids {
            let used = self.bookmarks.iter().any(|b| b.id == id)
                || self.history.iter().any(|h| h.id == id)
                || saved.iter().any(|b| b.id == id)
                || self.sessions().any(|s| s.bm.id == id);
            if !used {
                gone.push(id);
                self.session_secrets.remove(&id);
            }
        }
        if !gone.is_empty() {
            std::thread::spawn(move || gone.into_iter().for_each(store::delete_secret));
        }
    }

    /// Save a password in the system keyring, in the background.
    pub(super) fn keep_secret(&self, id: Uuid, secret: String) {
        let send = self.send();
        std::thread::spawn(move || {
            if let Err(e) = store::set_secret(id, &secret) {
                send(Event::Tell(e, false));
            }
        });
    }
}
