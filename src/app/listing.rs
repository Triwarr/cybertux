//! What's in a folder on the server: listing it, going elsewhere, searching and counting.

use super::*;

impl CyberTuxApp {
    /// Selected items that are currently visible. Items hidden by the search filter or
    /// "show hidden files" are never acted on, even if they were selected before.
    pub(super) fn selected_entries(&self) -> Arc<Vec<RemoteEntry>> {
        let Some(s) = self.session.as_ref().filter(|s| !s.selected.is_empty()) else { return Arc::default() };
        let list = self.visible_entries();
        let mut last = self.selection.borrow_mut();
        if let Some((l, sel, v)) = &*last {
            if Arc::ptr_eq(l, &list) && Arc::ptr_eq(sel, &s.selected) {
                return v.clone();
            }
        }
        let v: Arc<Vec<RemoteEntry>> = Arc::new(list.iter().filter(|e| s.selected.contains(&e.path)).cloned().collect());
        *last = Some((list, s.selected.clone(), v.clone()));
        v
    }

    /// The files to show: those of the current folder, or the search results.
    pub(super) fn visible_entries(&self) -> Arc<Vec<RemoteEntry>> {
        let Some(s) = &self.session else { return Arc::default() };
        let key = ListKey { version: self.version, filter: self.filter.to_lowercase(), sort: self.sort, asc: self.sort_asc, hidden: self.settings.show_hidden };
        if let Some((k, v)) = &*self.shown.borrow() {
            if *k == key {
                return v.clone();
            }
        }
        let shown = |e: &&RemoteEntry| self.settings.show_hidden || !hidden_name(&e.name);
        let mut v: Vec<RemoteEntry> = match &s.search {
            Some(f) => f.found.iter().filter(shown).cloned().collect(),
            None => s.entries.iter().filter(shown).filter(|e| self.filter.trim().is_empty() || sync::name_matches(self.filter.trim(), &e.name)).cloned().collect(),
        };
        let asc = self.sort_asc;
        v.sort_by(|a, b| {
            b.is_dir.cmp(&a.is_dir).then_with(|| {
                let o = match self.sort {
                    SortCol::Name => natural_cmp(&a.name, &b.name),
                    SortCol::Size => a.size.cmp(&b.size),
                    SortCol::Modified => a.modified.cmp(&b.modified),
                    SortCol::Permissions => a.permissions.cmp(&b.permissions),
                    SortCol::Folder => natural_cmp(&parent_path(&a.path), &parent_path(&b.path)).then_with(|| natural_cmp(&a.name, &b.name)),
                };
                if asc { o } else { o.reverse() }
            })
        });
        let v = Arc::new(v);
        *self.shown.borrow_mut() = Some((key, v.clone()));
        v
    }

    pub(super) fn list(&mut self, dir: String, select: Vec<String>) {
        // Never used before, so a late answer (also from another server) isn't mistaken.
        let gen = self.new_id();
        let Some(s) = &mut self.session else { return };
        s.list_gen = gen;
        s.loading = true;
        s.opening = Some(dir.clone());
        if !select.is_empty() {
            s.select_next = select;
        }
        let remote = s.remote.clone();
        let send = self.send();
        if self.said.is_none_or(|t| t.elapsed() > Duration::from_secs(4)) {
            self.status = format!("Listing directory {dir}…");
        }
        self.rt.spawn(async move {
            // Including CyberTux's own unfinished files, which are only shown with "hidden files".
            let list = |fix| {
                let (remote, dir) = (&remote, &dir);
                async move { remote.fresh(fix).await?.list_raw(dir).await }
            };
            let mut result = list(false).await;
            if result.as_ref().is_err_and(is_connection_error) {
                // It may have been closed because nothing happened for a while.
                result = list(true).await;
            }
            send(Event::Listed { gen, dir, result: result.map_err(Into::into) });
        });
    }

    pub(super) fn go(&mut self, dir: String) {
        self.end_search();
        // What was typed there was about the files of the folder we're leaving.
        self.filter.clear();
        let dir = norm_path(&dir);
        if let Some(s) = &mut self.session {
            s.start_nav();
            if s.cwd != dir {
                s.back.push(s.cwd.clone());
                s.fwd.clear();
            }
        }
        self.list(dir, vec![]);
    }

    pub(super) fn refresh(&mut self) {
        if let Some(s) = &self.session {
            self.hall.changed_there(&s.remote);
            let d = s.target();
            if let Some(q) = s.search.as_ref().map(|f| f.query.clone()) {
                self.start_search(q);
            }
            self.list(d, vec![]);
        }
    }

    /// Leave the search results and show the folder again.
    pub(super) fn close_search(&mut self) {
        if self.session.as_ref().is_some_and(|s| s.search.is_some()) {
            self.end_search();
            // Something may have been changed in the results.
            self.refresh();
        }
    }

    pub(super) fn end_search(&mut self) {
        if let Some(s) = &mut self.session {
            if let Some(f) = s.search.take() {
                f.cancel.store(true, Ordering::Relaxed);
                s.unselect();
                self.filter.clear();
                self.version += 1;
            }
        }
    }

    /// Look for files in the current folder and all its subfolders.
    pub(super) fn start_search(&mut self, query: String) {
        let id = self.new_id();
        let send = self.send();
        let hidden = self.settings.show_hidden;
        let Some(s) = &mut self.session else { return };
        if let Some(f) = &s.search {
            f.cancel.store(true, Ordering::Relaxed);
        }
        let cancel = Arc::new(AtomicBool::new(false));
        s.search = Some(Search {
            id,
            query: query.clone(),
            root: s.cwd.clone(),
            found: vec![],
            folders: 0,
            running: true,
            cancel: cancel.clone(),
            note: None,
        });
        s.unselect();
        self.version += 1;
        let (remote, root) = (s.remote.clone(), s.cwd.clone());
        self.rt.spawn(async move {
            let (mut total, mut folders, mut unreadable) = (0, 0, 0);
            let mut hits: Vec<RemoteEntry> = Vec::new();
            let mut last = Instant::now();
            let visible = |e: &RemoteEntry| hidden || !e.name.starts_with('.');
            let res = async {
                remote
                    .fresh(true)
                    .await?
                    .crawl(&root, &cancel, |dir, listing| {
                        let list = match listing {
                            Ok(l) => l,
                            Err(e) if dir == root || is_connection_error(&e) => return Err(e),
                            Err(_) => {
                                unreadable += 1;
                                return Ok(vec![]);
                            }
                        };
                        folders += 1;
                        hits.extend(list.iter().filter(|e| visible(e) && sync::name_matches(&query, &e.name)).cloned());
                        if last.elapsed() > Duration::from_millis(150) {
                            total += hits.len();
                            send(Event::SearchFound { id, items: std::mem::take(&mut hits), folders });
                            last = Instant::now();
                        }
                        if total + hits.len() >= MAX_FOUND {
                            cancel.store(true, Ordering::Relaxed);
                        }
                        let inside: Vec<RemoteEntry> = list.into_iter().filter(|e| visible(e)).collect();
                        Ok(subfolders(&inside))
                    })
                    .await
            }
            .await;
            total += hits.len();
            send(Event::SearchFound { id, items: hits, folders });
            let error = match res {
                Err(_) if cancel.load(Ordering::Relaxed) => None,
                Err(e) => Some(Problem::from(e)),
                Ok(_) => None,
            };
            let note = if total >= MAX_FOUND {
                Some(format!("stopped after {total} results"))
            } else if cancel.load(Ordering::Relaxed) {
                Some("stopped".into())
            } else if unreadable > 0 {
                Some(format!("{unreadable} folder(s) couldn't be opened"))
            } else {
                None
            };
            send(Event::SearchDone { id, note, error });
        });
    }

    /// Info → Calculate: add up everything in a folder.
    pub(super) fn calculate_size(&mut self) {
        let send = self.send();
        let Some(info) = &mut self.info_dlg else { return };
        let (id, remote) = (info.id, info.remote.clone());
        let (cancel, bytes, files) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicU64::new(0)), Arc::new(AtomicUsize::new(0)));
        info.calc = Calc::Running { cancel: cancel.clone(), bytes: bytes.clone(), files: files.clone() };
        let all = info.all.clone();
        self.rt.spawn(async move {
            let mut size = FolderSize::default();
            for e in all.iter().filter(|e| !e.is_dir) {
                size.files += 1;
                size.bytes += e.size.unwrap_or(0);
            }
            // The items themselves count when there are several.
            size.folders = if all.len() > 1 { all.iter().filter(|e| e.is_dir).count() } else { 0 };
            let res = async {
                let remote = remote.fresh(true).await?;
                for path in all.iter().filter(|e| e.is_dir).map(|e| &e.path) {
                    remote.crawl(path, &cancel, |dir, listing| {
                        let list = match listing {
                            Ok(l) => l,
                            Err(e) if dir == *path || is_connection_error(&e) => return Err(e),
                            Err(_) => {
                                size.unreadable += 1;
                                return Ok(vec![]);
                            }
                        };
                        for e in &list {
                            if e.is_dir {
                                size.folders += 1;
                            } else {
                                size.files += 1;
                                size.bytes += e.size.unwrap_or(0);
                            }
                        }
                        bytes.store(size.bytes, Ordering::Relaxed);
                        files.store(size.files, Ordering::Relaxed);
                        Ok(subfolders(&list))
                    })
                    .await?;
                }
                anyhow::Ok(())
            }
            .await;
            if !cancel.load(Ordering::Relaxed) {
                send(Event::SizeDone { id, result: res.map(|_| size).map_err(|e| crate::net::plain(&e)) });
            }
        });
    }
}
