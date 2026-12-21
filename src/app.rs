//! The CyberTux user interface, laid out like the Windows Cyberduck client:
//! menu bar, big-icon toolbar, path bar with Bookmarks/History toggles and
//! search, the file browser, a status bar and a separate Transfers window.

use crate::icon;
use crate::icons::{self, Icon};
use crate::model::*;
use crate::remote::{Remote, SharedRemote};
use crate::sftp::{self, HostKeyIssue};
use crate::store::{self, OverwriteMode, Settings};
use crate::transfers::{Job, Queue, Status};
use egui::{
    Align, Color32, CornerRadius, Id, Key, Layout, Modal, RichText, Sense, Stroke, TextEdit,
    TextureHandle, Vec2, ViewportBuilder, ViewportId,
};
use egui_extras::{Column, TableBuilder};
use russh::keys::PublicKey;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant, SystemTime};
use uuid::Uuid;

// Windows-like palette.
use crate::icons::pal::*;

enum Event {
    Connected { gen: u64, bm: Bookmark, remote: SharedRemote, start: String, secret: Option<String>, remember: bool },
    ConnectFailed { gen: u64, bm: Bookmark, secret: Option<String>, error: String, host: Option<HostKeyIssue> },
    Listed { gen: u64, dir: String, result: Result<Vec<RemoteEntry>, String>, select: Option<String> },
    OpDone { result: Result<String, String>, refresh: bool },
    MoveDone { result: Result<String, String>, not_moved: Vec<String>, from_clip: bool },
    TransferDone { dir: String, upload: bool, ok: bool },
    EditReady { local: PathBuf, remote: String },
    PickedUpload(Vec<PathBuf>, String),
    PickedDownloadDir(PathBuf, Vec<RemoteEntry>),
    PickedKey(PathBuf),
    PickedSettingsDir(PathBuf),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum View {
    Browser,
    Bookmarks,
    History,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SortCol {
    Name,
    Size,
    Modified,
    Permissions,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum InfoTab {
    General,
    Permissions,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PrefsTab {
    General,
    Browser,
    Transfers,
}

struct Session {
    bm: Bookmark,
    remote: SharedRemote,
    cwd: String,
    entries: Vec<RemoteEntry>,
    loading: bool,
    back: Vec<String>,
    fwd: Vec<String>,
    selected: HashSet<String>,
    anchor: Option<usize>,
    list_gen: u64,
    /// Back/forward stacks before the navigation in flight (restored if it fails).
    nav_undo: Option<(Vec<String>, Vec<String>)>,
}

struct ConnectDialog {
    bm: Bookmark,
    password: String,
    anonymous: bool,
    more: bool,
    error: Option<String>,
}

struct BookmarkEditor {
    bm: Bookmark,
    password: String,
    anonymous: bool,
    is_new: bool,
    error: Option<String>,
}

struct PwPrompt {
    bm: Bookmark,
    secret: String,
    remember: bool,
    message: String,
    passphrase: bool,
    focused: bool,
}

struct InfoDialog {
    entry: RemoteEntry,
    mode: u32,
    octal: String,
    tab: InfoTab,
}

struct EditWatch {
    local: PathBuf,
    remote_path: String,
    remote: SharedRemote,
    mtime: Option<SystemTime>,
}

enum Action {
    OpenConnection,
    QuickConnect(String),
    Connect(Bookmark),
    Disconnect,
    Reconnect,
    Refresh,
    GoTo(String),
    Back,
    Forward,
    Up,
    Open(RemoteEntry),
    Download(Vec<RemoteEntry>),
    DownloadTo(Vec<RemoteEntry>),
    Upload { folder: bool },
    NewFolder,
    GotoFolder,
    Rename(RemoteEntry),
    Delete(Vec<RemoteEntry>),
    Info(RemoteEntry),
    Edit(RemoteEntry),
    CopyUrl(RemoteEntry),
    NewBookmark,
    BookmarkFromSession,
    EditBookmark(Uuid),
    DuplicateBookmark(Uuid),
    DeleteBookmark(Uuid),
    ClearHistory,
    SetView(View),
    ShowTransfers,
    Preferences,
    About,
    SelectAll,
    /// Mark items to be moved with Paste.
    Cut(Vec<RemoteEntry>),
    /// Move the cut items into this folder.
    Paste(String),
    /// Move items into a folder (drag and drop inside the file list). The flag marks a
    /// Paste, whose cut items stay on the clipboard until they've actually been moved.
    Move(Vec<RemoteEntry>, String, bool),
    Quit,
}

pub struct CyberTuxApp {
    rt: tokio::runtime::Handle,
    tx: mpsc::Sender<Event>,
    rx: mpsc::Receiver<Event>,
    ctx: egui::Context,
    logo: TextureHandle,

    settings: Settings,
    bookmarks: Vec<Bookmark>,
    history: Vec<Bookmark>,
    session_secrets: HashMap<Uuid, String>,

    view: View,
    session: Option<Session>,
    conn_gen: u64,
    connecting: Option<String>,
    quick: String,
    filter: String,
    sort: SortCol,
    sort_asc: bool,
    selected_bookmark: Option<Uuid>,
    status: String,
    error: Option<(String, bool)>,

    connect_dlg: Option<ConnectDialog>,
    bm_editor: Option<BookmarkEditor>,
    pw_prompt: Option<PwPrompt>,
    host_prompt: Option<(HostKeyIssue, Bookmark, Option<String>)>,
    rename_dlg: Option<(RemoteEntry, String)>,
    newfolder_dlg: Option<String>,
    goto_dlg: Option<String>,
    delete_dlg: Option<Vec<RemoteEntry>>,
    info_dlg: Option<InfoDialog>,
    prefs_open: bool,
    prefs_tab: PrefsTab,
    about_open: bool,

    queue: Queue,
    transfers_open: bool,
    selected_transfer: Option<u64>,
    edits: Vec<EditWatch>,
    last_edit_poll: Instant,
    pending_actions: Vec<Action>,
    /// Items cut with Cut, waiting for Paste (only valid on the connection they came from).
    clipboard: Option<(SharedRemote, Vec<RemoteEntry>)>,
    /// Items being dragged inside the file list.
    drag_items: Option<Vec<RemoteEntry>>,
    /// Folder the dragged items would be moved into.
    move_hover: Option<String>,
    /// The "Enclosing Folder" button, which also accepts drops (move to the parent folder).
    up_rect: Option<egui::Rect>,
    /// A move is running (moves run one at a time).
    moving: bool,
    /// For Ctrl+V detection: when Ctrl was last held, and whether a plain V press was seen.
    ctrl_seen: Option<Instant>,
    v_plain: bool,
    /// "Transfers are still running" question shown when closing the window.
    quit_confirm: bool,
    /// The user confirmed quitting.
    quitting: bool,
    /// The error message already on screen (keys pressed before it appeared don't dismiss it).
    error_seen: Option<String>,
    /// Folder rows on screen last frame: (row rect, remote folder path).
    drop_targets: Vec<(egui::Rect, String)>,
    /// Folder the desktop drag is currently over (None = current folder).
    drop_hover: Option<String>,
}

impl CyberTuxApp {
    pub fn new(cc: &eframe::CreationContext<'_>, rt: tokio::runtime::Handle) -> Self {
        let (tx, rx) = mpsc::channel();
        let settings = store::load_settings();
        apply_style(&cc.egui_ctx, settings.appearance);
        let logo = cc.egui_ctx.load_texture("logo", icon::logo_image(), egui::TextureOptions::LINEAR);
        let bookmarks = store::load_bookmarks();
        let view = View::Bookmarks;
        Self {
            queue: {
                let _g = rt.enter();
                Queue::new(settings.max_parallel_transfers)
            },
            rt,
            tx,
            rx,
            ctx: cc.egui_ctx.clone(),
            logo,
            settings,
            bookmarks,
            history: store::load_history(),
            session_secrets: HashMap::new(),
            view,
            session: None,
            conn_gen: 0,
            connecting: None,
            quick: String::new(),
            filter: String::new(),
            sort: SortCol::Name,
            sort_asc: true,
            selected_bookmark: None,
            status: String::new(),
            error: None,
            connect_dlg: None,
            bm_editor: None,
            pw_prompt: None,
            host_prompt: None,
            rename_dlg: None,
            newfolder_dlg: None,
            goto_dlg: None,
            delete_dlg: None,
            info_dlg: None,
            prefs_open: false,
            prefs_tab: PrefsTab::General,
            about_open: false,
            transfers_open: false,
            selected_transfer: None,
            edits: Vec::new(),
            last_edit_poll: Instant::now(),
            pending_actions: Vec::new(),
            error_seen: None,
            clipboard: None,
            drag_items: None,
            move_hover: None,
            up_rect: None,
            moving: false,
            ctrl_seen: None,
            v_plain: false,
            quit_confirm: false,
            quitting: false,
            drop_targets: Vec::new(),
            drop_hover: None,
        }
    }

    // ------------------------------------------------------------------ helpers

    fn send(&self) -> impl Fn(Event) + Send + Sync + Clone + 'static {
        let tx = self.tx.clone();
        let ctx = self.ctx.clone();
        move |ev| {
            let _ = tx.send(ev);
            ctx.request_repaint();
        }
    }

    /// The cut items, if they belong to the current connection.
    fn clip_items(&self) -> Option<&Vec<RemoteEntry>> {
        let (r, items) = self.clipboard.as_ref()?;
        let s = self.session.as_ref()?;
        Arc::ptr_eq(r, &s.remote).then_some(items)
    }

    fn modal_open(&self) -> bool {
        self.connect_dlg.is_some()
            || self.pw_prompt.is_some()
            || self.host_prompt.is_some()
            || self.rename_dlg.is_some()
            || self.newfolder_dlg.is_some()
            || self.goto_dlg.is_some()
            || self.delete_dlg.is_some()
            || self.bm_editor.is_some()
            || self.error.is_some()
            || self.quit_confirm
    }

    fn save_bookmarks(&mut self) {
        if let Err(e) = store::save_bookmarks(&self.bookmarks) {
            self.error = Some((format!("Could not save bookmarks: {e}"), false));
        }
    }

    fn save_settings(&mut self) {
        let _ = store::save_settings(&self.settings);
    }

    /// Selected items that are currently visible. Items hidden by the search filter or
    /// "show hidden files" are never acted on, even if they were selected before.
    fn selected_entries(&self) -> Vec<RemoteEntry> {
        match &self.session {
            Some(s) => self.visible_entries().into_iter().filter(|e| s.selected.contains(&e.path)).collect(),
            None => vec![],
        }
    }

    fn visible_entries(&self) -> Vec<RemoteEntry> {
        let Some(s) = &self.session else { return vec![] };
        let f = self.filter.to_lowercase();
        let mut v: Vec<RemoteEntry> = s
            .entries
            .iter()
            .filter(|e| self.settings.show_hidden || !e.name.starts_with('.'))
            .filter(|e| f.is_empty() || e.name.to_lowercase().contains(&f))
            .cloned()
            .collect();
        let asc = self.sort_asc;
        v.sort_by(|a, b| {
            b.is_dir.cmp(&a.is_dir).then_with(|| {
                let o = match self.sort {
                    SortCol::Name => natural_cmp(&a.name, &b.name),
                    SortCol::Size => a.size.cmp(&b.size),
                    SortCol::Modified => a.modified.cmp(&b.modified),
                    SortCol::Permissions => a.permissions.cmp(&b.permissions),
                };
                if asc { o } else { o.reverse() }
            })
        });
        v
    }

    // ------------------------------------------------------------------ connecting

    fn needs_prompt(bm: &Bookmark) -> bool {
        match bm.protocol {
            Protocol::Sftp => bm.ssh_auth == SshAuth::Password,
            Protocol::Gcs => false,
            _ => !bm.username.trim().is_empty(),
        }
    }

    fn start_connect(&mut self, bm: Bookmark, typed_secret: Option<String>) {
        if let Err(e) = bm.validate() {
            self.error = Some((e, false));
            return;
        }
        let secret = typed_secret
            .filter(|s| !s.is_empty())
            .or_else(|| self.session_secrets.get(&bm.id).cloned())
            .or_else(|| if bm.save_secret { store::get_secret(bm.id) } else { None });
        if secret.is_none() && Self::needs_prompt(&bm) {
            let remember = bm.save_secret;
            self.pw_prompt = Some(PwPrompt {
                message: format!("Login to {} with username and password", bm.display_name()),
                bm,
                secret: String::new(),
                remember,
                passphrase: false,
                focused: false,
            });
            return;
        }
        let remember = bm.save_secret;
        self.connect(bm, secret, None, remember);
    }

    fn connect(&mut self, bm: Bookmark, secret: Option<String>, trusted: Option<PublicKey>, remember: bool) {
        self.conn_gen += 1;
        let gen = self.conn_gen;
        self.connecting = Some(bm.display_name());
        self.status = format!("Opening {} connection to {}…", bm.protocol.short(), bm.display_name());
        self.error = None;
        let send = self.send();
        self.rt.spawn(async move {
            match Remote::connect(&bm, secret.clone(), trusted).await {
                Ok((r, start)) => send(Event::Connected { gen, bm, remote: Arc::new(r), start, secret, remember }),
                Err(e) => {
                    let host = e.downcast_ref::<HostKeyIssue>().cloned();
                    send(Event::ConnectFailed { gen, bm, secret, error: format!("{e:#}"), host })
                }
            }
        });
    }

    fn disconnect(&mut self) {
        self.session = None;
        self.clipboard = None;
        self.drag_items = None;
        self.connecting = None;
        self.conn_gen += 1;
        self.view = View::Bookmarks;
        self.status = "Disconnected".into();
        self.ctx.send_viewport_cmd(egui::ViewportCommand::Title("CyberTux".into()));
    }

    fn add_history(&mut self, bm: &Bookmark) {
        let before: Vec<Uuid> = self.history.iter().map(|h| h.id).collect();
        self.history.retain(|h| !(h.protocol == bm.protocol && h.host == bm.host && h.port == bm.port && h.username == bm.username && h.path == bm.path));
        self.history.insert(0, bm.clone());
        self.history.truncate(30);
        let kept: HashSet<Uuid> = self.history.iter().map(|h| h.id).collect();
        self.forget_secrets(before.into_iter().filter(|id| !kept.contains(id)));
        let _ = store::save_history(&self.history);
    }

    /// Remove saved passwords of connections that no longer exist anywhere (not a bookmark,
    /// not in history), so the keyring doesn't fill up with orphaned secrets.
    fn forget_secrets(&mut self, ids: impl Iterator<Item = Uuid>) {
        for id in ids {
            let used = self.bookmarks.iter().any(|b| b.id == id)
                || self.history.iter().any(|h| h.id == id)
                || self.session.as_ref().is_some_and(|s| s.bm.id == id);
            if !used {
                store::delete_secret(id);
                self.session_secrets.remove(&id);
            }
        }
    }

    // ------------------------------------------------------------------ browsing

    fn list(&mut self, dir: String, select: Option<String>) {
        let Some(s) = &mut self.session else { return };
        s.list_gen += 1;
        s.loading = true;
        let gen = s.list_gen;
        let remote = s.remote.clone();
        let send = self.send();
        self.status = format!("Listing directory {dir}…");
        self.rt.spawn(async move {
            let result = remote.list(&dir).await.map_err(|e| format!("{e:#}"));
            send(Event::Listed { gen, dir, result, select });
        });
    }

    fn go(&mut self, dir: String) {
        let dir = norm_path(&dir);
        if let Some(s) = &mut self.session {
            s.nav_undo = Some((s.back.clone(), s.fwd.clone()));
            if s.cwd != dir {
                s.back.push(s.cwd.clone());
                s.fwd.clear();
            }
        }
        self.list(dir, None);
    }

    fn refresh(&mut self) {
        if let Some(s) = &self.session {
            let d = s.cwd.clone();
            self.list(d, None);
        }
    }

    fn run_op<F>(&mut self, refresh: bool, f: F)
    where
        F: FnOnce(SharedRemote) -> std::pin::Pin<Box<dyn std::future::Future<Output = anyhow::Result<String>> + Send>> + Send + 'static,
    {
        let Some(s) = &self.session else { return };
        let remote = s.remote.clone();
        let send = self.send();
        self.rt.spawn(async move {
            let result = f(remote).await.map_err(|e| format!("{e:#}"));
            send(Event::OpDone { result, refresh });
        });
    }

    fn queue_job(&mut self, job: Job, on_done: Option<Box<dyn FnOnce() + Send>>) {
        let Some(s) = &self.session else { return };
        let remote = s.remote.clone();
        self.queue_job_on(remote, job, on_done);
    }

    fn queue_job_on(&mut self, remote: SharedRemote, job: Job, on_done: Option<Box<dyn FnOnce() + Send>>) {
        let send = self.send();
        let notify: Arc<dyn Fn(&Job, bool) + Send + Sync> = Arc::new(move |job: &Job, ok| {
            send(Event::TransferDone { dir: job.remote_dir(), upload: job.is_upload(), ok });
        });
        self.queue.push(&self.rt, remote, job, self.settings.overwrite, on_done, notify);
        self.transfers_open = true;
    }

    fn download(&mut self, entries: Vec<RemoteEntry>, dir: PathBuf) {
        for e in entries {
            self.queue_job(Job::Download { remote: e.path, is_dir: e.is_dir, local_dir: dir.clone(), exact: None }, None);
        }
    }

    fn upload(&mut self, files: Vec<PathBuf>, remote_dir: String) {
        if let Some(s) = &self.session {
            if s.bm.protocol.is_cloud() && remote_dir == "/" {
                let what = if s.bm.protocol == Protocol::AzureBlob { "container" } else { "bucket" };
                self.error = Some((format!("Open a {what} first: files can't be uploaded to the top level. Double-click a {what}, or drop onto one."), false));
                return;
            }
        }
        for f in files {
            self.queue_job(Job::Upload { local: f, remote_dir: remote_dir.clone(), exact: None }, None);
        }
    }

    fn open_or_edit(&mut self, e: RemoteEntry, watch: bool) {
        let dir = store::cache_dir().join("edit").join(Uuid::new_v4().to_string());
        let local = dir.join(local_name(&e.name));
        let send = self.send();
        let (l2, r2) = (local.clone(), e.path.clone());
        let on_done: Box<dyn FnOnce() + Send> = Box::new(move || {
            open_path(&l2);
            if watch {
                send(Event::EditReady { local: l2, remote: r2 });
            }
        });
        self.queue_job(Job::Download { remote: e.path, is_dir: false, local_dir: dir, exact: Some(local) }, Some(on_done));
        self.transfers_open = false;
        self.status = format!("Opening {}…", e.name);
    }

    fn poll_edits(&mut self) {
        if self.last_edit_poll.elapsed() < Duration::from_secs(1) || self.edits.is_empty() {
            return;
        }
        self.last_edit_poll = Instant::now();
        let mut uploads = Vec::new();
        for w in &mut self.edits {
            let m = std::fs::metadata(&w.local).and_then(|m| m.modified()).ok();
            if m.is_some() && m != w.mtime {
                w.mtime = m;
                uploads.push((w.local.clone(), w.remote_path.clone(), w.remote.clone()));
            }
        }
        for (local, remote_path, remote) in uploads {
            let send = self.send();
            let notify: Arc<dyn Fn(&Job, bool) + Send + Sync> = Arc::new(move |job: &Job, ok| {
                send(Event::TransferDone { dir: job.remote_dir(), upload: true, ok });
            });
            self.status = format!("Uploading changes to {}", file_name(&remote_path));
            let job = Job::Upload { local, remote_dir: parent_path(&remote_path), exact: Some(remote_path) };
            self.queue.push(&self.rt, remote, job, OverwriteMode::Overwrite, None, notify);
        }
    }

    fn pick_files(&self, folder: bool, remote_dir: String) {
        let send = self.send();
        std::thread::spawn(move || {
            let d = rfd::FileDialog::new().set_title(if folder { "Upload Folder" } else { "Upload" });
            let picked = if folder { d.pick_folders() } else { d.pick_files() };
            if let Some(p) = picked {
                send(Event::PickedUpload(p, remote_dir));
            }
        });
    }

    // ------------------------------------------------------------------ events

    fn handle_events(&mut self) {
        while let Ok(ev) = self.rx.try_recv() {
            match ev {
                Event::Connected { gen, bm, remote, start, secret, remember } => {
                    if gen != self.conn_gen {
                        continue;
                    }
                    self.connecting = None;
                    if let Some(sec) = &secret {
                        self.session_secrets.insert(bm.id, sec.clone());
                        let known = self.bookmarks.iter().any(|b| b.id == bm.id);
                        if remember && known {
                            if let Err(e) = store::set_secret(bm.id, sec) {
                                self.status = e;
                            }
                        }
                    }
                    self.add_history(&bm);
                    self.ctx.send_viewport_cmd(egui::ViewportCommand::Title(format!("{} – CyberTux", bm.display_name())));
                    self.session = Some(Session {
                        bm,
                        remote,
                        cwd: start.clone(),
                        entries: vec![],
                        loading: true,
                        back: vec![],
                        fwd: vec![],
                        selected: HashSet::new(),
                        anchor: None,
                        list_gen: 0,
                        nav_undo: None,
                    });
                    self.view = View::Browser;
                    self.filter.clear();
                    self.list(start, None);
                }
                Event::ConnectFailed { gen, bm, secret, error, host } => {
                    if gen != self.conn_gen {
                        continue;
                    }
                    self.connecting = None;
                    self.status = "Connection failed".into();
                    if let Some(issue) = host {
                        self.status = "Verify the server's host key".into();
                        self.host_prompt = Some((issue, bm, secret));
                        continue;
                    }
                    let low = error.to_lowercase();
                    if low.contains("encrypted") {
                        self.pw_prompt = Some(PwPrompt {
                            message: "The private key is protected. Enter its passphrase.".into(),
                            remember: bm.save_secret,
                            bm,
                            secret: String::new(),
                            passphrase: true,
                            focused: false,
                        });
                    } else if is_auth_error(&low) && (Self::needs_prompt(&bm) || secret.is_some()) {
                        self.session_secrets.remove(&bm.id);
                        self.pw_prompt = Some(PwPrompt {
                            message: format!("Login failed: {}", first_line(&error)),
                            remember: bm.save_secret,
                            passphrase: bm.protocol == Protocol::Sftp && bm.ssh_auth == SshAuth::PrivateKey,
                            bm,
                            secret: String::new(),
                            focused: false,
                        });
                    } else {
                        self.error = Some((error, false));
                    }
                }
                Event::Listed { gen, dir, result, select } => {
                    let Some(s) = &mut self.session else { continue };
                    if gen != s.list_gen {
                        continue;
                    }
                    s.loading = false;
                    match result {
                        Ok(entries) => {
                            let changed = s.cwd != dir;
                            s.cwd = dir;
                            let n = entries.len();
                            s.entries = entries;
                            if changed {
                                s.selected.clear();
                                s.anchor = None;
                            } else {
                                let paths: HashSet<String> = s.entries.iter().map(|e| e.path.clone()).collect();
                                s.selected.retain(|p| paths.contains(p));
                            }
                            if let Some(sel) = select {
                                s.selected = HashSet::from([sel]);
                            }
                            let _ = n;
                            s.nav_undo = None;
                            let shown = s.entries.iter().filter(|e| self.settings.show_hidden || !e.name.starts_with('.')).count();
                            self.status = format!("{shown} {}", if shown == 1 { "File" } else { "Files" });
                        }
                        Err(e) => {
                            // Undo the back/forward change of a navigation that failed.
                            if let Some((back, fwd)) = s.nav_undo.take() {
                                s.back = back;
                                s.fwd = fwd;
                            }
                            // The folder we tried to open may have been deleted: re-read the
                            // current one so the list isn't stale.
                            let stale = s.cwd != dir;
                            self.status = "Listing failed".into();
                            let reconnect = is_connection_error(&e.to_lowercase());
                            self.error = Some((format!("Cannot list {dir}: {e}"), reconnect));
                            if stale && !reconnect {
                                self.refresh();
                            }
                        }
                    }
                }
                Event::MoveDone { result, not_moved, from_clip } => {
                    self.moving = false;
                    if from_clip {
                        // Keep only what wasn't moved, so a Paste can be retried.
                        if let Some((_, items)) = &mut self.clipboard {
                            items.retain(|e| not_moved.contains(&e.name));
                        }
                        if self.clipboard.as_ref().is_some_and(|(_, v)| v.is_empty()) {
                            self.clipboard = None;
                        }
                    }
                    match result {
                        Ok(msg) => self.status = msg,
                        Err(e) => {
                            let reconnect = is_connection_error(&e.to_lowercase());
                            self.error = Some((e, reconnect));
                        }
                    }
                    self.refresh();
                }
                Event::OpDone { result, refresh } => {
                    match result {
                        Ok(msg) => self.status = msg,
                        Err(e) => {
                            let reconnect = is_connection_error(&e.to_lowercase());
                            self.error = Some((e, reconnect));
                        }
                    }
                    if refresh {
                        self.refresh();
                    }
                }
                Event::TransferDone { dir, upload, ok } => {
                    if upload {
                        // While a folder is being opened, its listing will be fresh anyway.
                        if let Some(s) = self.session.as_ref().filter(|s| !s.loading) {
                            if s.cwd == dir || dir.starts_with(&format!("{}/", s.cwd)) || s.cwd == parent_path(&dir) {
                                self.refresh();
                            }
                        }
                    }
                    self.status = if ok {
                        format!("{} complete", if upload { "Upload" } else { "Download" })
                    } else {
                        format!("{} failed – see Transfers", if upload { "Upload" } else { "Download" })
                    };
                }
                Event::EditReady { local, remote } => {
                    if let Some(s) = &self.session {
                        let mtime = std::fs::metadata(&local).and_then(|m| m.modified()).ok();
                        self.status = format!("Editing {} – changes upload automatically when you save", file_name(&remote));
                        self.edits.push(EditWatch { local, remote_path: remote, remote: s.remote.clone(), mtime });
                    }
                }
                Event::PickedUpload(files, dir) => self.upload(files, dir),
                Event::PickedDownloadDir(dir, entries) => self.download(entries, dir),
                Event::PickedKey(p) => {
                    let p = p.to_string_lossy().into_owned();
                    let bm = if let Some(d) = &mut self.connect_dlg { Some(&mut d.bm) } else { self.bm_editor.as_mut().map(|d| &mut d.bm) };
                    if let Some(bm) = bm {
                        if bm.protocol == Protocol::Gcs { bm.username = p } else { bm.key_path = p }
                    }
                }
                Event::PickedSettingsDir(p) => {
                    self.settings.download_dir = p;
                    self.save_settings();
                }
            }
        }
    }

    // ------------------------------------------------------------------ actions

    fn apply(&mut self, action: Action) {
        match action {
            Action::OpenConnection => {
                self.connect_dlg = Some(ConnectDialog { bm: Bookmark { save_secret: false, ..Default::default() }, password: String::new(), anonymous: false, more: false, error: None });
            }
            Action::QuickConnect(s) => {
                let s = s.trim().to_string();
                if s.is_empty() {
                    return;
                }
                if let Some(b) = self.bookmarks.iter().find(|b| b.display_name() == s).cloned() {
                    self.start_connect(b, None);
                } else if let Some((b, pw)) = parse_url_secret(&s, None) {
                    let b = Bookmark { save_secret: false, ..b };
                    self.start_connect(b, pw);
                } else {
                    self.error = Some((format!("Cannot understand “{s}”. Use e.g. sftp://user@host or ftp://host"), false));
                }
            }
            Action::Connect(b) => self.start_connect(b, None),
            Action::Disconnect => self.disconnect(),
            Action::Reconnect => {
                if let Some(s) = self.session.take() {
                    let mut bm = s.bm.clone();
                    if s.cwd != "/" {
                        bm.path = s.cwd.clone();
                    }
                    self.error = None;
                    self.start_connect(bm, None);
                }
            }
            Action::Refresh => self.refresh(),
            Action::GoTo(d) => self.go(d),
            Action::Back => {
                if let Some(s) = &mut self.session {
                    s.nav_undo = Some((s.back.clone(), s.fwd.clone()));
                    if let Some(d) = s.back.pop() {
                        s.fwd.push(s.cwd.clone());
                        self.list(d, None);
                    }
                }
            }
            Action::Forward => {
                if let Some(s) = &mut self.session {
                    s.nav_undo = Some((s.back.clone(), s.fwd.clone()));
                    if let Some(d) = s.fwd.pop() {
                        s.back.push(s.cwd.clone());
                        self.list(d, None);
                    }
                }
            }
            Action::Up => {
                if let Some(s) = &self.session {
                    if s.cwd != "/" {
                        let (p, child) = (parent_path(&s.cwd), s.cwd.clone());
                        if let Some(s) = &mut self.session {
                            s.nav_undo = Some((s.back.clone(), s.fwd.clone()));
                            s.back.push(s.cwd.clone());
                            s.fwd.clear();
                        }
                        self.list(p, Some(child));
                    }
                }
            }
            Action::Open(e) => {
                if e.is_dir {
                    self.go(e.path);
                } else {
                    let dir = self.settings.download_dir.clone();
                    self.download(vec![e], dir);
                }
            }
            Action::Download(v) => {
                let dir = self.settings.download_dir.clone();
                self.download(v, dir);
            }
            Action::DownloadTo(v) => {
                let send = self.send();
                let start = self.settings.download_dir.clone();
                std::thread::spawn(move || {
                    if let Some(d) = rfd::FileDialog::new().set_title("Download To").set_directory(start).pick_folder() {
                        send(Event::PickedDownloadDir(d, v));
                    }
                });
            }
            Action::Upload { folder } => {
                if let Some(s) = &self.session {
                    self.pick_files(folder, s.cwd.clone());
                }
            }
            Action::NewFolder => self.newfolder_dlg = Some("Untitled Folder".into()),
            Action::GotoFolder => {
                self.goto_dlg = Some(self.session.as_ref().map(|s| s.cwd.clone()).unwrap_or_default());
            }
            Action::Rename(e) => {
                let n = e.name.clone();
                self.rename_dlg = Some((e, n));
            }
            Action::Delete(v) => {
                if v.is_empty() {
                    return;
                }
                if self.settings.confirm_delete {
                    self.delete_dlg = Some(v);
                } else {
                    self.do_delete(v);
                }
            }
            Action::Info(e) => {
                let mode = e.permissions.unwrap_or(0o644);
                self.info_dlg = Some(InfoDialog { entry: e, mode, octal: format!("{:o}", mode), tab: InfoTab::General });
            }
            Action::Edit(e) => self.open_or_edit(e, true),
            Action::CopyUrl(e) => {
                if let Some(s) = &self.session {
                    self.ctx.copy_text(entry_url(&s.bm, &e.path));
                    self.status = "URL copied to clipboard".into();
                }
            }
            Action::NewBookmark => {
                let bm = Bookmark::default();
                self.bm_editor = Some(BookmarkEditor { bm, password: String::new(), anonymous: false, is_new: true, error: None });
            }
            Action::BookmarkFromSession => {
                if let Some(s) = &self.session {
                    let mut bm = s.bm.clone();
                    bm.id = Uuid::new_v4();
                    bm.path = s.cwd.clone();
                    bm.save_secret = true;
                    let pw = self.session_secrets.get(&s.bm.id).cloned().unwrap_or_default();
                    self.bm_editor = Some(BookmarkEditor { bm, password: pw, anonymous: false, is_new: true, error: None });
                }
            }
            Action::EditBookmark(id) => {
                if let Some(bm) = self.bookmarks.iter().find(|b| b.id == id).cloned() {
                    let password = store::get_secret(id).unwrap_or_default();
                    let anonymous = matches!(bm.protocol, Protocol::Ftp | Protocol::Ftps) && bm.username == "anonymous";
                    self.bm_editor = Some(BookmarkEditor { bm, password, anonymous, is_new: false, error: None });
                }
            }
            Action::DuplicateBookmark(id) => {
                if let Some(mut bm) = self.bookmarks.iter().find(|b| b.id == id).cloned() {
                    let old = bm.id;
                    bm.id = Uuid::new_v4();
                    bm.name = format!("{} (copy)", bm.display_name());
                    if let Some(s) = store::get_secret(old) {
                        let _ = store::set_secret(bm.id, &s);
                    }
                    let i = self.bookmarks.iter().position(|b| b.id == old).map(|i| i + 1).unwrap_or(self.bookmarks.len());
                    self.selected_bookmark = Some(bm.id);
                    self.bookmarks.insert(i, bm);
                    self.save_bookmarks();
                }
            }
            Action::DeleteBookmark(id) => {
                self.bookmarks.retain(|b| b.id != id);
                store::delete_secret(id);
                self.save_bookmarks();
            }
            Action::ClearHistory => {
                let ids: Vec<Uuid> = self.history.drain(..).map(|h| h.id).collect();
                self.forget_secrets(ids.into_iter());
                let _ = store::save_history(&self.history);
            }
            Action::SetView(v) => {
                self.view = if self.view == v && v != View::Browser && self.session.is_some() { View::Browser } else { v };
            }
            Action::ShowTransfers => self.transfers_open = !self.transfers_open,
            Action::Preferences => self.prefs_open = true,
            Action::About => self.about_open = true,
            Action::Cut(items) if items.is_empty() => {
                self.clipboard = None;
                self.status = "Cut cancelled".into();
            }
            Action::Cut(items) => {
                if let Some(s) = &self.session {
                    let n = items.len();
                    self.clipboard = Some((s.remote.clone(), items));
                    self.status = format!("Cut {n} item(s). Open the destination folder and choose Paste (Ctrl+V).");
                }
            }
            Action::Paste(dest) => {
                match self.clip_items().cloned() {
                    Some(items) => self.apply(Action::Move(items, dest, true)),
                    None => self.clipboard = None,
                }
            }
            Action::Move(items, dest, from_clip) => {
                // One move at a time: two moves into the same folder could otherwise both
                // pass the name check and overwrite each other on FTP / cloud storage.
                if self.moving {
                    self.status = "Another move is still running; try again when it's done.".into();
                    return;
                }
                let Some(s) = &self.session else { return };
                let remote = s.remote.clone();
                let send = self.send();
                self.moving = true;
                self.status = format!("Moving {} item(s) to {dest}…", items.len());
                self.rt.spawn(async move {
                    let (result, not_moved) = match remote.move_items(&items, &dest).await {
                        Err(e) => (Err(format!("{e:#}")), items.iter().map(|e| e.name.clone()).collect()),
                        Ok((moved, skipped)) if skipped.is_empty() => (Ok(format!("Moved {moved} item(s) to {dest}")), vec![]),
                        Ok((moved, skipped)) => {
                            let list: Vec<String> = skipped.iter().map(|(name, why)| format!("• {name}: {why}")).collect();
                            let head = if moved == 0 { "Nothing was moved:".to_string() } else { format!("Moved {moved} item(s) to {dest}, but not:") };
                            (Err(format!("{head}\n{}", list.join("\n"))), skipped.into_iter().map(|(n, _)| n).collect())
                        }
                    };
                    send(Event::MoveDone { result, not_moved, from_clip });
                });
            }
            Action::SelectAll => {
                let all: HashSet<String> = self.visible_entries().into_iter().map(|e| e.path).collect();
                if let Some(s) = &mut self.session {
                    s.selected = all;
                }
            }
            Action::Quit => self.ctx.send_viewport_cmd(egui::ViewportCommand::Close), // asks first if transfers run
        }
    }

    fn do_delete(&mut self, v: Vec<RemoteEntry>) {
        let n = v.len();
        self.status = format!("Deleting {n} item(s)…");
        self.run_op(true, move |r| {
            Box::pin(async move {
                for e in &v {
                    r.delete(&e.path, e.is_dir, e.is_link).await.map_err(|err| anyhow::anyhow!("Cannot delete {}: {err}", e.name))?;
                }
                Ok(format!("Deleted {n} item(s)"))
            })
        });
    }

    // ------------------------------------------------------------------ UI: chrome

    fn menu_bar(&mut self, ui: &mut egui::Ui, acts: &mut Vec<Action>) {
        let connected = self.session.is_some();
        let sel = self.selected_entries();
        let one = if sel.len() == 1 { Some(sel[0].clone()) } else { None };
        egui::MenuBar::new().ui(ui, |ui| {
            ui.menu_button("File", |ui| {
                if ui.button("Open Connection…").clicked() {
                    acts.push(Action::OpenConnection);
                }
                ui.separator();
                if ui.add_enabled(one.as_ref().map(|e| e.is_dir).unwrap_or(false), egui::Button::new("Open")).clicked() {
                    acts.push(Action::Open(one.clone().unwrap()));
                }
                if ui.add_enabled(one.as_ref().map(|e| !e.is_dir).unwrap_or(false), egui::Button::new("Edit With Default Editor")).clicked() {
                    acts.push(Action::Edit(one.clone().unwrap()));
                }
                if ui.add_enabled(one.is_some(), egui::Button::new("Info")).clicked() {
                    acts.push(Action::Info(one.clone().unwrap()));
                }
                ui.separator();
                if ui.add_enabled(!sel.is_empty(), egui::Button::new("Download")).clicked() {
                    acts.push(Action::Download(sel.clone()));
                }
                if ui.add_enabled(!sel.is_empty(), egui::Button::new("Download To…")).clicked() {
                    acts.push(Action::DownloadTo(sel.clone()));
                }
                if ui.add_enabled(connected, egui::Button::new("Upload…")).clicked() {
                    acts.push(Action::Upload { folder: false });
                }
                if ui.add_enabled(connected, egui::Button::new("Upload Folder…")).clicked() {
                    acts.push(Action::Upload { folder: true });
                }
                ui.separator();
                if ui.add_enabled(connected, egui::Button::new("New Folder…")).clicked() {
                    acts.push(Action::NewFolder);
                }
                if ui.add_enabled(one.is_some(), egui::Button::new("Rename…")).clicked() {
                    acts.push(Action::Rename(one.clone().unwrap()));
                }
                if ui.add_enabled(!sel.is_empty(), egui::Button::new("Delete")).clicked() {
                    acts.push(Action::Delete(sel.clone()));
                }
                ui.separator();
                if ui.button("Exit").clicked() {
                    acts.push(Action::Quit);
                }
            });
            ui.menu_button("Edit", |ui| {
                if ui.add_enabled(!sel.is_empty(), egui::Button::new("Cut")).on_hover_text("Ctrl+X").clicked() {
                    acts.push(Action::Cut(sel.clone()));
                }
                let clip_n = self.clip_items().map(|v| v.len()).unwrap_or(0);
                if ui.add_enabled(clip_n > 0, egui::Button::new("Paste")).on_hover_text("Ctrl+V").clicked() {
                    acts.push(Action::Paste(self.session.as_ref().map(|s| s.cwd.clone()).unwrap_or_default()));
                }
                ui.separator();
                if ui.add_enabled(connected, egui::Button::new("Select All")).clicked() {
                    acts.push(Action::SelectAll);
                }
                if ui.add_enabled(one.is_some(), egui::Button::new("Copy URL")).clicked() {
                    acts.push(Action::CopyUrl(one.clone().unwrap()));
                }
                ui.separator();
                if ui.button("Preferences…").clicked() {
                    acts.push(Action::Preferences);
                }
            });
            ui.menu_button("View", |ui| {
                if ui.checkbox(&mut self.settings.show_hidden, "Show Hidden Files").changed() {
                    let _ = store::save_settings(&self.settings);
                }
                ui.menu_button("Appearance", |ui| {
                    for a in [store::Appearance::System, store::Appearance::Light, store::Appearance::Dark] {
                        if ui.radio(self.settings.appearance == a, a.label()).clicked() {
                            self.settings.appearance = a;
                            apply_style(ui.ctx(), a);
                            let _ = store::save_settings(&self.settings);
                            ui.close();
                        }
                    }
                });
                ui.separator();
                if ui.button("Toggle Bookmarks").clicked() {
                    acts.push(Action::SetView(View::Bookmarks));
                }
                if ui.button("History").clicked() {
                    acts.push(Action::SetView(View::History));
                }
            });
            ui.menu_button("Go", |ui| {
                if ui.add_enabled(connected, egui::Button::new("Refresh")).clicked() {
                    acts.push(Action::Refresh);
                }
                if ui.add_enabled(connected, egui::Button::new("Go to Folder…")).clicked() {
                    acts.push(Action::GotoFolder);
                }
                ui.separator();
                if ui.add_enabled(connected, egui::Button::new("Back")).clicked() {
                    acts.push(Action::Back);
                }
                if ui.add_enabled(connected, egui::Button::new("Forward")).clicked() {
                    acts.push(Action::Forward);
                }
                if ui.add_enabled(connected, egui::Button::new("Enclosing Folder")).clicked() {
                    acts.push(Action::Up);
                }
                ui.separator();
                if ui.add_enabled(connected, egui::Button::new("Disconnect")).clicked() {
                    acts.push(Action::Disconnect);
                }
            });
            ui.menu_button("Bookmark", |ui| {
                if ui.button("Toggle Bookmarks").clicked() {
                    acts.push(Action::SetView(View::Bookmarks));
                }
                ui.separator();
                if ui.button("New Bookmark").clicked() {
                    acts.push(Action::NewBookmark);
                }
                if ui.add_enabled(connected, egui::Button::new("Bookmark Current Folder")).clicked() {
                    acts.push(Action::BookmarkFromSession);
                }
                let sel_bm = self.selected_bookmark.filter(|id| self.bookmarks.iter().any(|b| b.id == *id));
                if ui.add_enabled(sel_bm.is_some(), egui::Button::new("Edit Bookmark")).clicked() {
                    acts.push(Action::EditBookmark(sel_bm.unwrap()));
                }
                if ui.add_enabled(sel_bm.is_some(), egui::Button::new("Delete Bookmark")).clicked() {
                    acts.push(Action::DeleteBookmark(sel_bm.unwrap()));
                }
                if !self.bookmarks.is_empty() {
                    ui.separator();
                    for b in &self.bookmarks {
                        if ui.button(b.display_name()).clicked() {
                            acts.push(Action::Connect(b.clone()));
                        }
                    }
                }
            });
            ui.menu_button("Window", |ui| {
                if ui.button("Transfers").clicked() {
                    acts.push(Action::ShowTransfers);
                }
            });
            ui.menu_button("Help", |ui| {
                if ui.button("About CyberTux").clicked() {
                    acts.push(Action::About);
                }
            });
        });
    }

    fn toolbar(&mut self, ui: &mut egui::Ui, acts: &mut Vec<Action>) {
        let connected = self.session.is_some();
        let sel = self.selected_entries();
        let one_file = sel.len() == 1 && !sel[0].is_dir;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            if tool_button(ui, Icon::Globe, "Open Connection", true).clicked() {
                acts.push(Action::OpenConnection);
            }
            ui.add_space(6.0);
            // Quick Connect: editable field + dropdown of bookmarks and history.
            ui.vertical(|ui| {
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    let r = ui.add(TextEdit::singleline(&mut self.quick).hint_text("Quick Connect").desired_width(190.0));
                    if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                        acts.push(Action::QuickConnect(self.quick.clone()));
                    }
                    let b = icons::icon_button(ui, Icon::Caret, false, true, "Bookmarks and history");
                    egui::Popup::menu(&b).show(|ui| {
                        ui.set_min_width(220.0);
                        if self.bookmarks.is_empty() && self.history.is_empty() {
                            ui.label(RichText::new("No bookmarks or history").color(muted()));
                        }
                        for bm in &self.bookmarks {
                            if ui.button(bm.display_name()).clicked() {
                                acts.push(Action::Connect(bm.clone()));
                            }
                        }
                        if !self.history.is_empty() {
                            ui.separator();
                            for bm in self.history.iter().take(10) {
                                if ui.button(bm.display_name()).clicked() {
                                    acts.push(Action::Connect(bm.clone()));
                                }
                            }
                        }
                    });
                });
                ui.label(RichText::new("Quick Connect").size(11.0).color(muted()));
            });
            ui.add_space(6.0);
            let action = tool_button(ui, Icon::Gear, "Action ▾", connected);
            egui::Popup::menu(&action).show(|ui| {
                self.entry_menu(ui, acts, &sel);
            });
            if tool_button(ui, Icon::Refresh, "Refresh", connected).clicked() {
                acts.push(Action::Refresh);
            }
            if tool_button(ui, Icon::Pencil, "Edit", connected && one_file).clicked() {
                acts.push(Action::Edit(sel[0].clone()));
            }
            if tool_button(ui, Icon::Upload, "Upload", connected).clicked() {
                acts.push(Action::Upload { folder: false });
            }
            let active = self.queue.active_count();
            let tlabel = if active > 0 { format!("Transfers ({active})") } else { "Transfers".into() };
            if tool_button(ui, Icon::Transfers, &tlabel, true).clicked() {
                acts.push(Action::ShowTransfers);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if tool_button(ui, Icon::Eject, "Disconnect", connected || self.connecting.is_some()).clicked() {
                    acts.push(Action::Disconnect);
                }
            });
        });
    }

    /// The shared item menu used by the Action button and the right-click menu.
    fn entry_menu(&self, ui: &mut egui::Ui, acts: &mut Vec<Action>, sel: &[RemoteEntry]) {
        let connected = self.session.is_some();
        let one = if sel.len() == 1 { Some(sel[0].clone()) } else { None };
        let perms = self.session.as_ref().map(|s| s.remote.supports_permissions()).unwrap_or(false);
        if ui.add_enabled(one.as_ref().map(|e| !e.is_dir).unwrap_or(false), egui::Button::new("Edit With Default Editor")).clicked() {
            acts.push(Action::Edit(one.clone().unwrap()));
        }
        if ui.add_enabled(one.is_some(), egui::Button::new(if perms { "Info / Permissions" } else { "Info" })).clicked() {
            acts.push(Action::Info(one.clone().unwrap()));
        }
        ui.separator();
        if ui.add_enabled(!sel.is_empty(), egui::Button::new("Download")).clicked() {
            acts.push(Action::Download(sel.to_vec()));
        }
        if ui.add_enabled(!sel.is_empty(), egui::Button::new("Download To…")).clicked() {
            acts.push(Action::DownloadTo(sel.to_vec()));
        }
        if ui.add_enabled(connected, egui::Button::new("Upload…")).clicked() {
            acts.push(Action::Upload { folder: false });
        }
        if ui.add_enabled(connected, egui::Button::new("Upload Folder…")).clicked() {
            acts.push(Action::Upload { folder: true });
        }
        ui.separator();
        if ui.add_enabled(connected, egui::Button::new("New Folder…")).clicked() {
            acts.push(Action::NewFolder);
        }
        if ui.add_enabled(one.is_some(), egui::Button::new("Rename…")).clicked() {
            acts.push(Action::Rename(one.clone().unwrap()));
        }
        if ui.add_enabled(!sel.is_empty(), egui::Button::new("Delete")).clicked() {
            acts.push(Action::Delete(sel.to_vec()));
        }
        ui.separator();
        if ui.add_enabled(!sel.is_empty(), egui::Button::new("Cut")).on_hover_text("Ctrl+X").clicked() {
            acts.push(Action::Cut(sel.to_vec()));
        }
        // Paste goes into the right-clicked folder, or the current folder.
        let cwd = self.session.as_ref().map(|s| s.cwd.clone()).unwrap_or_default();
        let (dest, label) = match &one {
            Some(e) if e.is_dir => (e.path.clone(), format!("Paste into “{}”", e.name)),
            _ => (cwd, "Paste".to_string()),
        };
        let n = self.clip_items().map(|v| v.len()).unwrap_or(0);
        let label = if n > 0 { format!("{label} ({n} item{})", if n == 1 { "" } else { "s" }) } else { label };
        if ui.add_enabled(n > 0, egui::Button::new(label)).on_hover_text("Ctrl+V").clicked() {
            acts.push(Action::Paste(dest));
        }
        ui.separator();
        if ui.add_enabled(one.is_some(), egui::Button::new("Copy URL")).clicked() {
            acts.push(Action::CopyUrl(one.clone().unwrap()));
        }
        if ui.add_enabled(connected, egui::Button::new("Refresh")).clicked() {
            acts.push(Action::Refresh);
        }
    }

    fn path_bar(&mut self, ui: &mut egui::Ui, acts: &mut Vec<Action>) {
        ui.horizontal(|ui| {
            let bm_on = self.view == View::Bookmarks;
            let hi_on = self.view == View::History;
            if icons::icon_button(ui, Icon::Book, bm_on, true, "Bookmarks").clicked() {
                acts.push(Action::SetView(View::Bookmarks));
            }
            if icons::icon_button(ui, Icon::Clock, hi_on, true, "History").clicked() {
                acts.push(Action::SetView(View::History));
            }
            ui.separator();
            let connected = self.session.is_some() && self.view == View::Browser;
            let (can_back, can_fwd, cwd) = match &self.session {
                Some(s) => (!s.back.is_empty(), !s.fwd.is_empty(), s.cwd.clone()),
                None => (false, false, String::new()),
            };
            if icons::icon_button(ui, Icon::Back, false, connected && can_back, "Back").clicked() {
                acts.push(Action::Back);
            }
            if icons::icon_button(ui, Icon::Forward, false, connected && can_fwd, "Forward").clicked() {
                acts.push(Action::Forward);
            }
            let up_hot = self.move_hover.is_some() && self.move_hover.as_deref() == Some(parent_path(&cwd).as_str()) && self.drag_items.is_some();
            let up = icons::icon_button(ui, Icon::Up, up_hot, connected && cwd != "/", "Enclosing Folder (drop items here to move them up)");
            self.up_rect = (connected && cwd != "/").then_some(up.rect);
            if up.clicked() {
                acts.push(Action::Up);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_enabled(
                    connected,
                    TextEdit::singleline(&mut self.filter).hint_text("Search").desired_width(180.0),
                );
                // Path dropdown listing the current folder and its parents.
                ui.add_enabled_ui(connected, |ui| {
                    let w = ui.available_width() - 4.0;
                    egui::ComboBox::from_id_salt("pathcombo")
                        .width(w.max(120.0))
                        .selected_text(if cwd.is_empty() { "—".to_string() } else { cwd.clone() })
                        .show_ui(ui, |ui| {
                            let mut p = cwd.clone();
                            loop {
                                if ui.selectable_label(p == cwd, p.clone()).clicked() && p != cwd {
                                    acts.push(Action::GoTo(p.clone()));
                                }
                                if p == "/" {
                                    break;
                                }
                                p = parent_path(&p);
                            }
                        });
                });
            });
        });
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if self.connecting.is_some() || self.session.as_ref().map(|s| s.loading).unwrap_or(false) {
                ui.spinner();
            }
            ui.label(RichText::new(&self.status).size(12.0));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if let Some(s) = &self.session {
                    let secure = !matches!(s.bm.protocol, Protocol::Ftp | Protocol::WebDav)
                        && !(s.bm.protocol.is_cloud() && crate::cloud::base_url(&s.bm).starts_with("http://"));
                    ui.label(RichText::new(s.bm.subtitle()).size(12.0).color(muted()));
                    let (r, resp) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
                    icons::paint(ui.painter(), r, if secure { Icon::Lock } else { Icon::Unlock }, if secure { success() } else { error() });
                    resp.on_hover_text(if secure { "Encrypted connection" } else { "Unencrypted connection: passwords are sent in plain text" });
                }
                if !self.edits.is_empty() {
                    ui.label(RichText::new(format!("Editing {} file(s)", self.edits.len())).size(12.0).color(muted()));
                }
                if !self.filter.is_empty() && self.view == View::Browser {
                    let shown = self.visible_entries().len();
                    let total = self.session.as_ref().map(|s| s.entries.len()).unwrap_or(0);
                    ui.label(RichText::new(format!("Search: {shown} of {total} shown")).size(12.0).color(accent()));
                }
            });
        });
    }

    // ------------------------------------------------------------------ UI: browser

    fn browser(&mut self, ui: &mut egui::Ui, acts: &mut Vec<Action>) {
        let Some(sess) = &self.session else {
            self.welcome(ui, acts);
            return;
        };
        let entries = self.visible_entries();
        let selected = sess.selected.clone();
        let anchor = sess.anchor;
        let show_perms = sess.remote.supports_permissions();
        let mut new_sel: Option<(HashSet<String>, Option<usize>)> = None;
        let drop_hover = self.drop_hover.clone();
        let move_hover = self.move_hover.clone();
        let cut_paths: HashSet<String> = self.clip_items().map(|v| v.iter().map(|e| e.path.clone()).collect()).unwrap_or_default();
        let mut drag_start: Option<Vec<RemoteEntry>> = None;
        let mut drop_targets: Vec<(egui::Rect, String)> = Vec::new();
        let mods = ui.input(|i| i.modifiers);
        let row_h = 22.0;

        let mut sort_click: Option<SortCol> = None;
        let avail = ui.available_size();
        let mut table = TableBuilder::new(ui)
            .striped(false)
            .resizable(true)
            .sense(Sense::click_and_drag())
            .cell_layout(Layout::left_to_right(Align::Center))
            .column(Column::remainder().at_least(200.0).clip(true))
            .column(Column::initial(90.0).at_least(60.0))
            .column(Column::initial(150.0).at_least(80.0));
        if show_perms {
            table = table.column(Column::initial(95.0).at_least(60.0));
        }
        table = table.min_scrolled_height(avail.y - 30.0).max_scroll_height(f32::INFINITY);
        let sort = self.sort;
        let asc = self.sort_asc;

        table
            .header(24.0, |mut h| {
                let mut head = |h: &mut egui_extras::TableRow, label: &str, c: SortCol| {
                    h.col(|ui| {
                        let r = ui.add(egui::Label::new(RichText::new(label).strong()).sense(Sense::click()));
                        if r.clicked() {
                            sort_click = Some(c);
                        }
                        if sort == c {
                            let (ar, _) = ui.allocate_exact_size(Vec2::splat(12.0), Sense::hover());
                            icons::paint(ui.painter(), ar, if asc { Icon::SortUp } else { Icon::SortDown }, muted());
                        }
                    });
                };
                head(&mut h, "Filename", SortCol::Name);
                head(&mut h, "Size", SortCol::Size);
                head(&mut h, "Modified", SortCol::Modified);
                if show_perms {
                    head(&mut h, "Permissions", SortCol::Permissions);
                }
            })
            .body(|body| {
                body.rows(row_h, entries.len(), |mut row| {
                    let i = row.index();
                    let e = &entries[i];
                    let target = e.is_dir && (drop_hover.as_deref() == Some(e.path.as_str()) || move_hover.as_deref() == Some(e.path.as_str()));
                    row.set_selected(selected.contains(&e.path) || target);
                    let cut = cut_paths.contains(&e.path);
                    row.col(|ui| {
                        let (r, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                        icons::paint(ui.painter(), r, if e.is_dir { Icon::Folder } else { Icon::File }, muted());
                        if cut {
                            // Cut items look faded until they're pasted, like in a file manager.
                            ui.painter().rect_filled(r, CornerRadius::ZERO, bg().gamma_multiply(0.6));
                        }
                        ui.add_space(4.0);
                        if cut {
                            ui.label(RichText::new(&e.name).color(Color32::from_gray(150)).italics());
                        } else {
                            ui.label(&e.name);
                        }
                    });
                    row.col(|ui| {
                        ui.label(RichText::new(e.size.map(fmt_size).unwrap_or_else(|| "--".into())).color(muted()));
                    });
                    row.col(|ui| {
                        ui.label(RichText::new(e.modified.map(fmt_time).unwrap_or_default()).color(muted()));
                    });
                    if show_perms {
                        row.col(|ui| {
                            ui.label(RichText::new(e.permissions.map(|p| fmt_perms(p, e.is_dir)).unwrap_or_default()).monospace().color(muted()));
                        });
                    }
                    let resp = row.response();
                    if e.is_dir {
                        drop_targets.push((resp.interact_rect, e.path.clone()));
                    }
                    if resp.drag_started_by(egui::PointerButton::Primary) {
                        // Drag the whole selection if this row is part of it, else just this row.
                        let items: Vec<RemoteEntry> = if selected.contains(&e.path) {
                            entries.iter().filter(|x| selected.contains(&x.path)).cloned().collect()
                        } else {
                            new_sel = Some((HashSet::from([e.path.clone()]), Some(i)));
                            vec![e.clone()]
                        };
                        drag_start = Some(items);
                    }
                    if resp.clicked() || resp.secondary_clicked() {
                        let mut s = selected.clone();
                        let mut a = anchor;
                        if resp.secondary_clicked() {
                            if !s.contains(&e.path) {
                                s = HashSet::from([e.path.clone()]);
                                a = Some(i);
                            }
                        } else if mods.command {
                            if !s.remove(&e.path) {
                                s.insert(e.path.clone());
                            }
                            a = Some(i);
                        } else if mods.shift && anchor.is_some() {
                            let (lo, hi) = {
                                let x = anchor.unwrap().min(entries.len().saturating_sub(1));
                                (x.min(i), x.max(i))
                            };
                            s = entries[lo..=hi].iter().map(|e| e.path.clone()).collect();
                        } else {
                            s = HashSet::from([e.path.clone()]);
                            a = Some(i);
                        }
                        new_sel = Some((s, a));
                    }
                    if resp.double_clicked() {
                        acts.push(Action::Open(e.clone()));
                    }
                    resp.context_menu(|ui| {
                        let sel: Vec<RemoteEntry> = if selected.contains(&e.path) {
                            entries.iter().filter(|x| selected.contains(&x.path)).cloned().collect()
                        } else {
                            vec![e.clone()]
                        };
                        if sel.len() == 1 && sel[0].is_dir {
                            if ui.button("Open").clicked() {
                                acts.push(Action::Open(sel[0].clone()));
                            }
                            ui.separator();
                        }
                        self.entry_menu(ui, acts, &sel);
                    });
                });
            });

        // Click on empty space clears selection; right-click offers folder actions.
        let rest = ui.allocate_response(ui.available_size().max(Vec2::new(1.0, 1.0)), Sense::click());
        if rest.clicked() {
            new_sel = Some((HashSet::new(), None));
        }
        let clip_n = self.clip_items().map(|v| v.len()).unwrap_or(0);
        let cwd_now = self.session.as_ref().map(|s| s.cwd.clone()).unwrap_or_default();
        rest.context_menu(|ui| {
            let label = if clip_n > 0 { format!("Paste ({clip_n} item{})", if clip_n == 1 { "" } else { "s" }) } else { "Paste".into() };
            if ui.add_enabled(clip_n > 0, egui::Button::new(label)).on_hover_text("Ctrl+V").clicked() {
                acts.push(Action::Paste(cwd_now.clone()));
            }
            ui.separator();
            if ui.button("New Folder…").clicked() {
                acts.push(Action::NewFolder);
            }
            if ui.button("Upload…").clicked() {
                acts.push(Action::Upload { folder: false });
            }
            if ui.button("Upload Folder…").clicked() {
                acts.push(Action::Upload { folder: true });
            }
            if ui.button("Refresh").clicked() {
                acts.push(Action::Refresh);
            }
        });

        if let Some(c) = sort_click {
            if self.sort == c {
                self.sort_asc = !self.sort_asc;
            } else {
                self.sort = c;
                self.sort_asc = true;
            }
        }
        self.drop_targets = drop_targets;
        if let (Some((s, a)), Some(sess)) = (new_sel, &mut self.session) {
            sess.selected = s;
            sess.anchor = a;
        }
        if drag_start.is_some() {
            self.drag_items = drag_start;
        }
        self.internal_drag(ui, acts);
    }

    /// Dragging items inside the file list: highlight the folder under the pointer, show
    /// what will happen next to the pointer, and move the items when the button is released.
    fn internal_drag(&mut self, ui: &egui::Ui, acts: &mut Vec<Action>) {
        let Some(items) = self.drag_items.clone() else {
            self.move_hover = None;
            return;
        };
        let ctx = ui.ctx().clone();
        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.drag_items = None;
            self.move_hover = None;
            return;
        }
        let Some(sess) = &self.session else {
            self.drag_items = None;
            return;
        };
        let cwd = sess.cwd.clone();
        let cloud = sess.bm.protocol.is_cloud();
        let pos = ctx.pointer_latest_pos();
        // A folder can't be dropped into itself or into one of the dragged folders.
        let invalid = |p: &str| items.iter().any(|e| p == e.path || p.starts_with(&format!("{}/", e.path)));
        let mut target = pos
            .and_then(|p| self.drop_targets.iter().find(|(r, _)| r.contains(p)).map(|(_, d)| d.clone()))
            .filter(|d| !invalid(d));
        let mut via_up = false;
        if target.is_none() {
            if let (Some(p), Some(r)) = (pos, self.up_rect) {
                let parent = parent_path(&cwd);
                // Items can't be moved up to the bucket list of cloud storage.
                if r.contains(p) && !(cloud && parent == "/") {
                    target = Some(parent);
                    via_up = true;
                }
            }
        }
        self.move_hover = target.clone();

        if let Some(p) = pos {
            let what = if items.len() == 1 { format!("“{}”", items[0].name) } else { format!("{} items", items.len()) };
            let folder_name = |t: &str| if t == "/" { "/".to_string() } else { file_name(t) };
            let text = match &target {
                Some(t) if via_up => format!("Move {what} up to “{}”", folder_name(t)),
                Some(t) => format!("Move {what} into “{}”", folder_name(t)),
                None => format!("Drag {what} onto a folder (Esc to cancel)"),
            };
            let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, Id::unique("cybertux_drag")));
            let galley = painter.layout_no_wrap(text, egui::FontId::proportional(13.0), Color32::WHITE);
            let rect = egui::Rect::from_min_size(p + Vec2::new(16.0, 14.0), galley.size() + Vec2::new(20.0, 10.0));
            painter.rect_filled(rect, CornerRadius::same(5), if target.is_some() { accent_fill() } else { Color32::from_gray(90) });
            painter.galley(rect.min + Vec2::new(10.0, 5.0), galley, Color32::WHITE);
        }
        ctx.set_cursor_icon(if target.is_some() { egui::CursorIcon::Grabbing } else { egui::CursorIcon::NoDrop });

        if ctx.input(|i| i.pointer.primary_released() || !i.pointer.primary_down()) {
            self.drag_items = None;
            self.move_hover = None;
            if let Some(t) = target {
                acts.push(Action::Move(items, t, false));
            }
        }
        ctx.request_repaint();
    }

    fn welcome(&mut self, ui: &mut egui::Ui, acts: &mut Vec<Action>) {
        ui.vertical_centered(|ui| {
            ui.add_space(ui.available_height() * 0.2);
            ui.add(egui::Image::new(&self.logo).fit_to_exact_size(Vec2::splat(96.0)));
            ui.add_space(8.0);
            if let Some(c) = &self.connecting {
                ui.horizontal(|ui| {
                    ui.add_space((ui.available_width() - 200.0) / 2.0);
                    ui.spinner();
                    ui.label(format!("Connecting to {c}…"));
                });
            } else {
                ui.label(RichText::new("Not connected").size(16.0).color(muted()));
                ui.add_space(8.0);
                if ui.button("Open Connection…").clicked() {
                    acts.push(Action::OpenConnection);
                }
            }
        });
    }

    // ------------------------------------------------------------------ UI: bookmarks & history

    fn bookmark_list(&mut self, ui: &mut egui::Ui, acts: &mut Vec<Action>, history: bool) {
        let list = if history { self.history.clone() } else { self.bookmarks.clone() };
        egui::Panel::bottom(if history { "hist_bar" } else { "bm_bar" })
            .frame(egui::Frame::new().fill(toolbar_bg()).inner_margin(4.0).stroke(Stroke::new(1.0, border())))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    if history {
                        if ui.button("Clear History").clicked() {
                            acts.push(Action::ClearHistory);
                        }
                    } else {
                        if icons::icon_button(ui, Icon::Plus, false, true, "New Bookmark").clicked() {
                            acts.push(Action::NewBookmark);
                        }
                        let sel = self.selected_bookmark.filter(|id| self.bookmarks.iter().any(|b| b.id == *id));
                        if icons::icon_button(ui, Icon::Pencil, false, sel.is_some(), "Edit Bookmark").clicked() {
                            acts.push(Action::EditBookmark(sel.unwrap()));
                        }
                        if icons::icon_button(ui, Icon::Minus, false, sel.is_some(), "Delete Bookmark").clicked() {
                            acts.push(Action::DeleteBookmark(sel.unwrap()));
                        }
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(RichText::new(format!("{} {}", list.len(), match (history, list.len()) { (true, _) => "Recent", (false, 1) => "Bookmark", _ => "Bookmarks" })).color(muted()));
                    });
                });
            });
        egui::CentralPanel::default().frame(egui::Frame::new().fill(bg())).show(ui, |ui| {
            if list.is_empty() {
                ui.vertical_centered(|ui| {
                    ui.add_space(60.0);
                    ui.label(RichText::new(if history { "No recent connections" } else { "No bookmarks yet" }).size(15.0).color(muted()));
                    if !history {
                        ui.add_space(6.0);
                        if ui.button("New Bookmark").clicked() {
                            acts.push(Action::NewBookmark);
                        }
                    }
                });
                return;
            }
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                for bm in &list {
                    let selected = !history && self.selected_bookmark == Some(bm.id);
                    let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 58.0), Sense::click());
                    let p = ui.painter();
                    if selected {
                        p.rect_filled(rect, CornerRadius::ZERO, select_bg());
                    } else if resp.hovered() {
                        p.rect_filled(rect, CornerRadius::ZERO, hover_bg());
                    }
                    p.line_segment([rect.left_bottom(), rect.right_bottom()], Stroke::new(1.0, line()));
                    let icon_rect = egui::Rect::from_min_size(rect.min + Vec2::new(10.0, 9.0), Vec2::splat(40.0));
                    p.rect_filled(icon_rect, CornerRadius::same(6), protocol_color(bm.protocol));
                    p.text(icon_rect.center(), egui::Align2::CENTER_CENTER, bm.protocol.short(), egui::FontId::proportional(match bm.protocol.short().len() { 0..=4 => 11.0, 5..=6 => 9.0, _ => 7.5 }), Color32::WHITE);
                    let x = rect.min.x + 62.0;
                    p.text(egui::pos2(x, rect.min.y + 8.0), egui::Align2::LEFT_TOP, bm.display_name(), egui::FontId::proportional(14.0), text());
                    let host = bm.url();
                    p.text(egui::pos2(x, rect.min.y + 26.0), egui::Align2::LEFT_TOP, host, egui::FontId::proportional(12.0), muted());
                    if !bm.username.is_empty() {
                        p.text(egui::pos2(x, rect.min.y + 41.0), egui::Align2::LEFT_TOP, &bm.username, egui::FontId::proportional(11.0), muted());
                    }
                    if resp.clicked() && !history {
                        self.selected_bookmark = Some(bm.id);
                    }
                    if resp.double_clicked() {
                        acts.push(Action::Connect(bm.clone()));
                    }
                    resp.context_menu(|ui| {
                        if ui.button("Connect").clicked() {
                            acts.push(Action::Connect(bm.clone()));
                        }
                        if !history {
                            ui.separator();
                            if ui.button("Edit Bookmark").clicked() {
                                acts.push(Action::EditBookmark(bm.id));
                            }
                            if ui.button("Duplicate Bookmark").clicked() {
                                acts.push(Action::DuplicateBookmark(bm.id));
                            }
                            if ui.button("Delete Bookmark").clicked() {
                                acts.push(Action::DeleteBookmark(bm.id));
                            }
                        } else if ui.button("Add to Bookmarks").clicked() {
                            let mut b = bm.clone();
                            b.id = Uuid::new_v4();
                            b.save_secret = true;
                            self.bm_editor = Some(BookmarkEditor { bm: b, password: String::new(), anonymous: false, is_new: true, error: None });
                        }
                    });
                }
            });
        });
    }

    // ------------------------------------------------------------------ UI: dialogs

    fn dialogs(&mut self, ctx: &egui::Context, acts: &mut Vec<Action>) {
        let send_key = self.send();
        // Open Connection
        if let Some(d) = &mut self.connect_dlg {
            let mut close = false;
            let mut go = false;
            Modal::new(Id::unique("connect_dlg")).show(ctx, |ui| {
                ui.set_width(440.0);
                ui.heading("Open Connection");
                ui.add_space(6.0);
                let pick = connection_form(ui, &mut d.bm, &mut d.password, &mut d.anonymous, false, &mut d.more);
                if pick {
                    pick_key(send_key.clone());
                }
                ui.add_space(4.0);
                ui.checkbox(&mut d.bm.save_secret, "Save password in system keyring");
                // The message disappears as soon as the form is valid again.
                if d.error.is_some() {
                    let mut c = d.bm.clone();
                    if d.anonymous {
                        c.username = "anonymous".into();
                    }
                    if c.validate().is_ok() {
                        d.error = None;
                    }
                }
                if let Some(e) = &d.error {
                    ui.label(RichText::new(e).color(error()));
                }
                ui.add_space(8.0);
                ui.separator();
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.add(egui::Button::new(RichText::new("  Connect  ").color(Color32::WHITE)).fill(accent_fill())).clicked() {
                            go = true;
                        }
                        if ui.button("  Cancel  ").clicked() {
                            close = true;
                        }
                    });
                });
                if ui.input(|i| i.key_pressed(Key::Enter)) {
                    go = true;
                }
                if ui.input(|i| i.key_pressed(Key::Escape)) {
                    close = true;
                }
            });
            if go {
                let mut check = d.bm.clone();
                if d.anonymous {
                    check.username = "anonymous".into();
                }
                if let Err(e) = check.validate() {
                    d.error = Some(e);
                    go = false;
                }
            }
            if go {
                let d = self.connect_dlg.take().unwrap();
                let mut bm = d.bm;
                if d.anonymous {
                    bm.username = "anonymous".into();
                }
                let remember = bm.save_secret;
                let pw = if d.anonymous { Some("anonymous@".to_string()) } else { Some(d.password) };
                if let Err(e) = bm.validate() {
                    self.error = Some((e, false));
                } else {
                    // Quick connections are added to history; the password lives in memory only
                    // unless the user asked to save it.
                    if remember {
                        if let Some(p) = pw.as_ref().filter(|p| !p.is_empty()) {
                            let _ = store::set_secret(bm.id, p);
                        }
                    }
                    let pw = pw.filter(|p| !p.is_empty());
                    if pw.is_none() && Self::needs_prompt(&bm) {
                        self.start_connect(bm, None);
                    } else {
                        if let Some(p) = &pw {
                            self.session_secrets.insert(bm.id, p.clone());
                        }
                        self.connect(bm, pw, None, false);
                    }
                }
            } else if close {
                self.connect_dlg = None;
            }
        }

        // Password / passphrase prompt
        if let Some(p) = &mut self.pw_prompt {
            let mut go = false;
            let mut cancel = false;
            Modal::new(Id::unique("pw_prompt")).show(ctx, |ui| {
                ui.set_width(380.0);
                ui.horizontal(|ui| {
                    ui.add(egui::Image::new(&self.logo).fit_to_exact_size(Vec2::splat(42.0)));
                    ui.vertical(|ui| {
                        ui.heading(if p.passphrase { "Private Key Passphrase" } else { "Login" });
                        let col = if p.message.starts_with("Login failed") { error() } else { muted() };
                        ui.label(RichText::new(&p.message).color(col));
                    });
                });
                ui.add_space(8.0);
                egui::Grid::new("pwgrid").num_columns(2).spacing([8.0, 6.0]).show(ui, |ui| {
                    if !p.passphrase && p.bm.protocol != Protocol::Gcs {
                        ui.label(p.bm.protocol.user_label());
                        ui.add(TextEdit::singleline(&mut p.bm.username).desired_width(240.0));
                        ui.end_row();
                    }
                    ui.label(if p.passphrase { "Passphrase" } else { p.bm.protocol.secret_label() });
                    let r = ui.add(TextEdit::singleline(&mut p.secret).password(true).desired_width(240.0));
                    if !p.focused {
                        r.request_focus();
                        p.focused = true;
                    }
                    ui.end_row();
                });
                ui.checkbox(&mut p.remember, "Save in system keyring");
                ui.add_space(6.0);
                ui.separator();
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add(egui::Button::new(RichText::new("  Login  ").color(Color32::WHITE)).fill(accent_fill())).clicked() {
                        go = true;
                    }
                    if ui.button("  Cancel  ").clicked() {
                        cancel = true;
                    }
                });
                if ui.input(|i| i.key_pressed(Key::Enter)) {
                    go = true;
                }
                if ui.input(|i| i.key_pressed(Key::Escape)) {
                    cancel = true;
                }
            });
            if go {
                let p = self.pw_prompt.take().unwrap();
                let mut bm = p.bm;
                bm.save_secret = p.remember;
                // Keep a saved bookmark's username + keyring preference in sync.
                if let Some(b) = self.bookmarks.iter_mut().find(|b| b.id == bm.id) {
                    b.username = bm.username.clone();
                    b.save_secret = p.remember;
                    let _ = store::save_bookmarks(&self.bookmarks);
                }
                if !p.remember {
                    store::delete_secret(bm.id);
                }
                self.connect(bm, Some(p.secret), None, p.remember);
            } else if cancel {
                self.pw_prompt = None;
                self.status = "Login cancelled".into();
            }
        }

        // Host key verification
        if let Some((issue, _, _)) = &self.host_prompt {
            let mut accept = false;
            let mut cancel = false;
            let changed = matches!(issue, HostKeyIssue::Changed { .. });
            let (host, fp) = match issue {
                HostKeyIssue::Unknown { host, fingerprint, .. } | HostKeyIssue::Changed { host, fingerprint, .. } => (host.clone(), fingerprint.clone()),
            };
            Modal::new(Id::unique("host_prompt")).show(ctx, |ui| {
                ui.set_width(460.0);
                if changed {
                    ui.heading(RichText::new("Host key mismatch").color(error()));
                    ui.label(format!("The host key for {host} does not match the one saved before. Someone could be intercepting your connection, or the server was reinstalled."));
                } else {
                    ui.heading("Unknown fingerprint");
                    ui.label(format!("The authenticity of host {host} can't be established. Verify the fingerprint with the server administrator before continuing."));
                }
                ui.add_space(6.0);
                ui.label(RichText::new(&fp).monospace());
                ui.add_space(8.0);
                ui.separator();
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let label = if changed { "  Replace key and connect  " } else { "  Allow  " };
                    if ui.button(label).clicked() {
                        accept = true;
                    }
                    if ui.button("  Cancel  ").clicked() {
                        cancel = true;
                    }
                });
            });
            if accept {
                let (issue, bm, secret) = self.host_prompt.take().unwrap();
                let (host, port, key) = match issue {
                    HostKeyIssue::Unknown { host, port, key, .. } | HostKeyIssue::Changed { host, port, key, .. } => (host, port, key),
                };
                if let Err(e) = sftp::trust_host_key(&host, port, &key) {
                    self.status = format!("Could not save host key: {e}");
                }
                let remember = bm.save_secret;
                self.connect(bm, secret, Some(key), remember);
            } else if cancel {
                self.host_prompt = None;
            }
        }

        // New folder
        if let Some(name) = &mut self.newfolder_dlg {
            let mut go = false;
            let mut cancel = false;
            Modal::new(Id::unique("newfolder")).show(ctx, |ui| {
                ui.set_width(340.0);
                let cloud_root = self.session.as_ref().map(|s| s.bm.protocol.is_cloud() && s.cwd == "/").unwrap_or(false);
                let azure = self.session.as_ref().map(|s| s.bm.protocol == Protocol::AzureBlob).unwrap_or(false);
                ui.heading(if cloud_root { if azure { "Create new container" } else { "Create new bucket" } } else { "Create new folder" });
                if cloud_root {
                    ui.label(RichText::new("Bucket names must be lowercase letters, digits, dots and dashes.").small().color(muted()));
                }
                let r = ui.add(TextEdit::singleline(name).desired_width(f32::INFINITY));
                r.request_focus();
                ui.add_space(6.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button("  Create  ").clicked() {
                        go = true;
                    }
                    if ui.button("  Cancel  ").clicked() {
                        cancel = true;
                    }
                });
                go |= ui.input(|i| i.key_pressed(Key::Enter));
                cancel |= ui.input(|i| i.key_pressed(Key::Escape));
            });
            if go {
                let name = self.newfolder_dlg.take().unwrap();
                if let Some(s) = &self.session {
                    let path = join_path(&s.cwd, name.trim());
                    let n = name.clone();
                    if !name.trim().is_empty() && !name.contains('/') {
                        self.run_op(true, move |r| Box::pin(async move {
                            r.mkdir(&path).await?;
                            Ok(format!("Created folder {n}"))
                        }));
                    }
                }
            } else if cancel {
                self.newfolder_dlg = None;
            }
        }

        // Go to folder
        if let Some(p) = &mut self.goto_dlg {
            let mut go = false;
            let mut cancel = false;
            Modal::new(Id::unique("goto")).show(ctx, |ui| {
                ui.set_width(380.0);
                ui.heading("Go to folder");
                let r = ui.add(TextEdit::singleline(p).desired_width(f32::INFINITY));
                r.request_focus();
                ui.add_space(6.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button("  Go  ").clicked() {
                        go = true;
                    }
                    if ui.button("  Cancel  ").clicked() {
                        cancel = true;
                    }
                });
                go |= ui.input(|i| i.key_pressed(Key::Enter));
                cancel |= ui.input(|i| i.key_pressed(Key::Escape));
            });
            if go {
                let p = self.goto_dlg.take().unwrap();
                let base = self.session.as_ref().map(|s| s.cwd.clone()).unwrap_or("/".into());
                let target = if p.starts_with('/') { p } else { format!("{base}/{p}") };
                acts.push(Action::GoTo(target));
            } else if cancel {
                self.goto_dlg = None;
            }
        }

        // Rename
        if let Some((e, name)) = &mut self.rename_dlg {
            let mut go = false;
            let mut cancel = false;
            Modal::new(Id::unique("rename")).show(ctx, |ui| {
                ui.set_width(360.0);
                ui.heading(format!("Rename “{}”", e.name));
                let r = ui.add(TextEdit::singleline(name).desired_width(f32::INFINITY));
                r.request_focus();
                ui.add_space(6.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button("  Rename  ").clicked() {
                        go = true;
                    }
                    if ui.button("  Cancel  ").clicked() {
                        cancel = true;
                    }
                });
                go |= ui.input(|i| i.key_pressed(Key::Enter));
                cancel |= ui.input(|i| i.key_pressed(Key::Escape));
            });
            if go {
                let (e, name) = self.rename_dlg.take().unwrap();
                let name = name.trim().to_string();
                if name == "." || name == ".." || name.contains('/') {
                    self.error = Some((format!("“{name}” isn't a valid name."), false));
                } else if !name.is_empty() && name != e.name {
                    let parent = parent_path(&e.path);
                    let to = join_path(&parent, &name);
                    self.run_op(true, move |r| Box::pin(async move {
                        // Never overwrite: some servers (FTP, cloud storage) would silently replace it.
                        if r.list(&parent).await?.iter().any(|x| x.name == name) {
                            anyhow::bail!("Can't rename to “{name}”: an item with that name already exists.");
                        }
                        r.rename(&e.path, &to, e.is_dir && !e.is_link).await?;
                        Ok(format!("Renamed to {name}"))
                    }));
                }
            } else if cancel {
                self.rename_dlg = None;
            }
        }

        // Delete confirmation
        if let Some(v) = &self.delete_dlg {
            let mut go = false;
            let mut cancel = false;
            Modal::new(Id::unique("delete")).show(ctx, |ui| {
                ui.set_width(380.0);
                ui.heading("Delete");
                let what = if v.len() == 1 { format!("“{}”", v[0].name) } else { format!("{} items", v.len()) };
                ui.label(format!("Do you want to delete {what}? This cannot be undone."));
                if v.iter().any(|e| e.is_dir) {
                    ui.label(RichText::new("Folders are deleted with everything inside them.").color(error()));
                }
                ui.add_space(6.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add(egui::Button::new(RichText::new("  Delete  ").color(Color32::WHITE)).fill(danger_fill())).clicked() {
                        go = true;
                    }
                    if ui.button("  Cancel  ").clicked() {
                        cancel = true;
                    }
                });
                cancel |= ui.input(|i| i.key_pressed(Key::Escape));
            });
            if go {
                let v = self.delete_dlg.take().unwrap();
                self.do_delete(v);
            } else if cancel {
                self.delete_dlg = None;
            }
        }

        // Bookmark editor (a separate window, like Cyberduck's)
        if let Some(ed) = &mut self.bm_editor {
            let mut open = true;
            let mut save = false;
            let mut connect = false;
            let mut more = true;
            egui::Window::new(if ed.is_new { "New Bookmark" } else { "Edit Bookmark" })
                .id(Id::unique("bm_editor"))
                .collapsible(false)
                .resizable(false)
                .open(&mut open)
                .default_width(460.0)
                .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                .show(ctx, |ui| {
                    egui::Grid::new("bmname").num_columns(2).spacing([8.0, 6.0]).min_col_width(110.0).show(ui, |ui| {
                        ui.label("Nickname");
                        let hint = ed.bm.display_name();
                        ui.add(TextEdit::singleline(&mut ed.bm.name).hint_text(hint).desired_width(300.0));
                        ui.end_row();
                    });
                    let pick = connection_form(ui, &mut ed.bm, &mut ed.password, &mut ed.anonymous, true, &mut more);
                    if pick {
                        pick_key(send_key.clone());
                    }
                    ui.checkbox(&mut ed.bm.save_secret, "Save password in system keyring");
                    if let Some(e) = &ed.error {
                        ui.label(RichText::new(e).color(error()));
                    }
                    ui.add_space(6.0);
                    ui.separator();
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.add(egui::Button::new(RichText::new("  Save  ").color(Color32::WHITE)).fill(accent_fill())).clicked() {
                            save = true;
                        }
                        if ui.button("  Save & Connect  ").clicked() {
                            save = true;
                            connect = true;
                        }
                    });
                });
            if save {
                let mut bm = ed.bm.clone();
                if ed.anonymous {
                    bm.username = "anonymous".into();
                }
                match bm.validate() {
                    Err(e) => ed.error = Some(e),
                    Ok(()) => {
                        let pw = ed.password.clone();
                        let warn = if bm.save_secret && !pw.is_empty() {
                            store::set_secret(bm.id, &pw).err()
                        } else {
                            if !bm.save_secret {
                                store::delete_secret(bm.id);
                            }
                            None
                        };
                        if !pw.is_empty() {
                            self.session_secrets.insert(bm.id, pw.clone());
                        }
                        match self.bookmarks.iter_mut().find(|b| b.id == bm.id) {
                            Some(b) => *b = bm.clone(),
                            None => self.bookmarks.push(bm.clone()),
                        }
                        self.selected_bookmark = Some(bm.id);
                        self.bm_editor = None;
                        self.save_bookmarks();
                        if let Some(w) = warn {
                            self.status = w;
                        }
                        if connect {
                            acts.push(Action::Connect(bm));
                        }
                    }
                }
            } else if !open {
                self.bm_editor = None;
            }
        }

        if self.quit_confirm {
            let n = self.queue.active_count();
            let mut quit = false;
            let mut stay = false;
            Modal::new(Id::unique("quit_confirm")).show(ctx, |ui| {
                ui.set_width(400.0);
                ui.heading("Transfers in progress");
                ui.label(format!("{n} transfer(s) are still running. Quitting stops them."));
                ui.label(RichText::new("Stopped uploads leave the files on the server unchanged; stopped downloads are removed.").small().color(muted()));
                if !self.edits.is_empty() {
                    ui.label(RichText::new("Files you are editing will no longer be uploaded when you save them.").small().color(muted()));
                }
                ui.add_space(6.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add(egui::Button::new(RichText::new("  Quit  ").color(Color32::WHITE)).fill(danger_fill())).clicked() {
                        quit = true;
                    }
                    if ui.button("  Keep running  ").clicked() {
                        stay = true;
                    }
                });
                stay |= ui.input(|i| i.key_pressed(Key::Escape));
            });
            if self.queue.active_count() == 0 && !stay {
                quit = true; // everything finished while the question was open
            }
            if quit {
                dbg_log("quit confirmed");
                self.quit_confirm = false;
                self.quitting = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            } else if stay {
                self.quit_confirm = false;
            }
        }

        self.info_window(ctx);
        self.prefs_window(ctx);
        self.about_window(ctx);

        // Error dialog
        if let Some((msg, reconnect)) = self.error.clone() {
            let mut close = false;
            let fresh_error = self.error_seen.as_deref() != Some(msg.as_str());
            Modal::new(Id::unique("error")).show(ctx, |ui| {
                ui.set_width(440.0);
                ui.heading(RichText::new("Error").color(error()));
                ui.add_space(4.0);
                egui::ScrollArea::vertical().max_height(220.0).show(ui, |ui| {
                    ui.label(&msg);
                });
                ui.add_space(8.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button("  OK  ").clicked() {
                        close = true;
                    }
                    if reconnect && ui.button("  Reconnect  ").clicked() {
                        acts.push(Action::Reconnect);
                        close = true;
                    }
                    if ui.button("Copy").clicked() {
                        ui.ctx().copy_text(msg.clone());
                    }
                });
                if fresh_error {
                    return;
                }
                close |= ui.input(|i| i.key_pressed(Key::Escape) || i.key_pressed(Key::Enter));
            });
            self.error_seen = Some(msg.clone());
            if close {
                self.error = None;
                self.error_seen = None;
            }
        }
    }

    fn info_window(&mut self, ctx: &egui::Context) {
        let Some(info) = &mut self.info_dlg else { return };
        let perms_ok = self.session.as_ref().map(|s| s.remote.supports_permissions()).unwrap_or(false);
        let mut open = true;
        let mut apply: Option<(String, u32)> = None;
        let url = self.session.as_ref().map(|s| entry_url(&s.bm, &info.entry.path)).unwrap_or_default();
        egui::Window::new(format!("{} – Info", info.entry.name))
            .id(Id::unique("info"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(380.0)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut info.tab, InfoTab::General, "General");
                    if perms_ok {
                        ui.selectable_value(&mut info.tab, InfoTab::Permissions, "Permissions");
                    }
                });
                ui.separator();
                match info.tab {
                    InfoTab::General => {
                        egui::Grid::new("infogrid").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
                            ui.label(RichText::new("Name").color(muted()));
                            ui.label(&info.entry.name);
                            ui.end_row();
                            ui.label(RichText::new("Kind").color(muted()));
                            ui.label(if info.entry.is_dir { "Folder".to_string() } else { kind_of(&info.entry.name) });
                            ui.end_row();
                            ui.label(RichText::new("Size").color(muted()));
                            ui.label(info.entry.size.map(|s| format!("{} ({s} bytes)", fmt_size(s))).unwrap_or_else(|| "--".into()));
                            ui.end_row();
                            ui.label(RichText::new("Where").color(muted()));
                            ui.label(parent_path(&info.entry.path));
                            ui.end_row();
                            ui.label(RichText::new("Modified").color(muted()));
                            ui.label(info.entry.modified.map(fmt_time).unwrap_or_else(|| "Unknown".into()));
                            ui.end_row();
                            if let Some(p) = info.entry.permissions {
                                ui.label(RichText::new("Permissions").color(muted()));
                                ui.label(format!("{} ({:o})", fmt_perms(p, info.entry.is_dir), p));
                                ui.end_row();
                            }
                            ui.label(RichText::new("URL").color(muted()));
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(&url).small());
                                if ui.small_button("Copy").clicked() {
                                    ui.ctx().copy_text(url.clone());
                                }
                            });
                            ui.end_row();
                        });
                    }
                    InfoTab::Permissions => {
                        let mut m = info.mode;
                        egui::Grid::new("permgrid").num_columns(4).spacing([16.0, 6.0]).show(ui, |ui| {
                            ui.label("");
                            ui.label(RichText::new("Read").strong());
                            ui.label(RichText::new("Write").strong());
                            ui.label(RichText::new("Execute").strong());
                            ui.end_row();
                            for (who, shift) in [("Owner", 6), ("Group", 3), ("Others", 0)] {
                                ui.label(who);
                                for bit in [4u32, 2, 1] {
                                    let mask = bit << shift;
                                    let mut on = m & mask != 0;
                                    if ui.checkbox(&mut on, "").changed() {
                                        if on { m |= mask } else { m &= !mask }
                                    }
                                }
                                ui.end_row();
                            }
                        });
                        if m != info.mode {
                            info.mode = m;
                            info.octal = format!("{:o}", m);
                        }
                        ui.horizontal(|ui| {
                            ui.label("Octal");
                            if ui.add(TextEdit::singleline(&mut info.octal).desired_width(60.0)).changed() {
                                if let Ok(v) = u32::from_str_radix(info.octal.trim(), 8) {
                                    if v <= 0o7777 {
                                        info.mode = v;
                                    }
                                }
                            }
                            ui.label(RichText::new(fmt_perms(info.mode, info.entry.is_dir)).monospace().color(muted()));
                        });
                        ui.add_space(6.0);
                        if ui.button("  Apply  ").clicked() {
                            apply = Some((info.entry.path.clone(), info.mode));
                        }
                    }
                }
            });
        if let Some((path, mode)) = apply {
            if let Some(i) = &mut self.info_dlg {
                i.entry.permissions = Some(mode);
            }
            self.run_op(true, move |r| Box::pin(async move {
                r.chmod(&path, mode).await?;
                Ok(format!("Changed permissions to {:o}", mode))
            }));
        }
        if !open {
            self.info_dlg = None;
        }
    }

    fn prefs_window(&mut self, ctx: &egui::Context) {
        if !self.prefs_open {
            return;
        }
        let mut open = true;
        let mut changed = false;
        let mut pick_dir = false;
        let mut limit_changed = None;
        egui::Window::new("Preferences")
            .id(Id::unique("prefs"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(420.0)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut self.prefs_tab, PrefsTab::General, "General");
                    ui.selectable_value(&mut self.prefs_tab, PrefsTab::Browser, "Browser");
                    ui.selectable_value(&mut self.prefs_tab, PrefsTab::Transfers, "Transfers");
                });
                ui.separator();
                let s = &mut self.settings;
                match self.prefs_tab {
                    PrefsTab::General => {
                        changed |= ui.checkbox(&mut s.confirm_delete, "Confirm before deleting files").changed();
                        ui.add_space(4.0);
                        ui.label(RichText::new(format!("Settings folder: {}", store::config_dir().display())).small().color(muted()));
                    }
                    PrefsTab::Browser => {
                        changed |= ui.checkbox(&mut s.show_hidden, "Show hidden files").changed();
                        ui.horizontal(|ui| {
                            ui.label("Appearance");
                            for a in [store::Appearance::System, store::Appearance::Light, store::Appearance::Dark] {
                                if ui.radio(s.appearance == a, a.label()).clicked() && s.appearance != a {
                                    s.appearance = a;
                                    changed = true;
                                }
                            }
                        });
                    }
                    PrefsTab::Transfers => {
                        egui::Grid::new("tgrid").num_columns(2).spacing([8.0, 8.0]).show(ui, |ui| {
                            ui.label("Download folder");
                            ui.horizontal(|ui| {
                                ui.label(s.download_dir.display().to_string());
                                if ui.button("Choose…").clicked() {
                                    pick_dir = true;
                                }
                            });
                            ui.end_row();
                            ui.label("Simultaneous transfers");
                            let mut n = s.max_parallel_transfers;
                            if ui.add(egui::Slider::new(&mut n, 1..=10)).changed() {
                                s.max_parallel_transfers = n;
                                limit_changed = Some(n);
                                changed = true;
                            }
                            ui.end_row();
                            ui.label("If file exists");
                            egui::ComboBox::from_id_salt("ow").selected_text(s.overwrite.label()).show_ui(ui, |ui| {
                                for m in [OverwriteMode::Overwrite, OverwriteMode::Skip, OverwriteMode::Rename] {
                                    changed |= ui.selectable_value(&mut s.overwrite, m, m.label()).changed();
                                }
                            });
                            ui.end_row();
                        });
                    }
                }
            });
        if let Some(n) = limit_changed {
            let _g = self.rt.enter();
            self.queue.set_limit(n);
        }
        if changed {
            apply_style(ctx, self.settings.appearance);
            self.save_settings();
        }
        if pick_dir {
            let send = self.send();
            let start = self.settings.download_dir.clone();
            std::thread::spawn(move || {
                if let Some(d) = rfd::FileDialog::new().set_directory(start).pick_folder() {
                    send(Event::PickedSettingsDir(d));
                }
            });
        }
        if !open {
            self.prefs_open = false;
        }
    }

    fn about_window(&mut self, ctx: &egui::Context) {
        if !self.about_open {
            return;
        }
        let mut open = true;
        egui::Window::new("About CyberTux")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.vertical_centered(|ui| {
                    ui.add(egui::Image::new(&self.logo).fit_to_exact_size(Vec2::splat(96.0)));
                    ui.heading("CyberTux");
                    ui.label(format!("Version {}", env!("CARGO_PKG_VERSION")));
                    ui.add_space(4.0);
                    ui.label("A clean-room implementation of Cyberduck for Linux and Windows.");
                    ui.label(RichText::new("SFTP · FTP · FTPS · WebDAV · S3 · Azure · Google Cloud Storage · Backblaze B2").small().color(muted()));
                    ui.add_space(4.0);
                    ui.label(RichText::new("© 2026 Triwarr · GNU GPL v3 or later").small().color(muted()));
                    ui.label(RichText::new("Written from scratch; not affiliated with iterate GmbH, the makers of Cyberduck.").small().color(muted()));
                });
            });
        if !open {
            self.about_open = false;
        }
    }

    // ------------------------------------------------------------------ UI: transfers window

    fn transfers_window(&mut self, ctx: &egui::Context) {
        if !self.transfers_open {
            return;
        }
        let mut close = false;
        ctx.show_viewport_immediate(
            ViewportId::from_hash_of("transfers"),
            ViewportBuilder::default()
                .with_title("Transfers")
                .with_inner_size([620.0, 380.0])
                .with_min_inner_size([420.0, 200.0])
                .with_icon(Arc::new(icon::icon_data())),
            |ui, _class| {
                if ui.ctx().input(|i| i.viewport().close_requested()) {
                    close = true;
                }
                self.transfers_ui(ui);
            },
        );
        if close {
            self.transfers_open = false;
        }
    }

    fn transfers_ui(&mut self, ui: &mut egui::Ui) {
        let ctx = &ui.ctx().clone();
        let sel = self.selected_transfer.and_then(|id| self.queue.items.iter().find(|t| t.id == id).cloned());
        egui::Panel::top("ttool").frame(egui::Frame::new().fill(toolbar_bg()).inner_margin(4.0)).show(ui, |ui| {
            ui.horizontal(|ui| {
                let st = sel.as_ref().map(|t| t.status());
                let retryable = matches!(st, Some(Status::Failed(_)) | Some(Status::Cancelled));
                if tool_button(ui, Icon::Play, "Resume", retryable).clicked() {
                    if let Some(t) = &sel {
                        self.retry(t.id);
                    }
                }
                let reloadable = matches!(st, Some(Status::Done) | Some(Status::Failed(_)) | Some(Status::Cancelled));
                if tool_button(ui, Icon::Refresh, "Reload", reloadable).clicked() {
                    if let Some(t) = &sel {
                        self.retry(t.id);
                    }
                }
                if tool_button(ui, Icon::Stop, "Stop", sel.as_ref().map(|t| t.is_active()).unwrap_or(false)).clicked() {
                    if let Some(t) = &sel {
                        t.progress.cancel.store(true, Ordering::Relaxed);
                    }
                }
                if tool_button(ui, Icon::Remove, "Remove", sel.as_ref().map(|t| !t.is_active()).unwrap_or(false)).clicked() {
                    if let Some(t) = &sel {
                        let id = t.id;
                        self.queue.items.retain(|x| x.id != id);
                        self.selected_transfer = None;
                    }
                }
                if tool_button(ui, Icon::Broom, "Clean Up", self.queue.items.iter().any(|t| !t.is_active())).clicked() {
                    self.queue.clear_finished();
                }
                let done_dl = sel.as_ref().filter(|t| t.status() == Status::Done && !t.job.is_upload()).and_then(|t| local_target(&t.job));
                if tool_button(ui, Icon::OpenFile, "Open", done_dl.is_some()).clicked() {
                    open_path(done_dl.as_ref().unwrap());
                }
                let show = sel.as_ref().and_then(|t| local_target(&t.job)).and_then(|p| p.parent().map(|x| x.to_path_buf()));
                if tool_button(ui, Icon::ShowFolder, "Show", show.is_some()).clicked() {
                    open_path(show.as_ref().unwrap());
                }
            });
        });
        egui::Panel::bottom("tbottom").frame(egui::Frame::new().fill(toolbar_bg()).inner_margin(6.0)).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label("Connections:");
                let mut n = self.settings.max_parallel_transfers;
                egui::ComboBox::from_id_salt("conns").width(50.0).selected_text(n.to_string()).show_ui(ui, |ui| {
                    for i in 1..=10 {
                        ui.selectable_value(&mut n, i, i.to_string());
                    }
                });
                if n != self.settings.max_parallel_transfers {
                    self.settings.max_parallel_transfers = n;
                    let _g = self.rt.enter();
                    self.queue.set_limit(n);
                    self.save_settings();
                }
                if !self.edits.is_empty() {
                    ui.separator();
                    ui.label(format!("Watching {} edited file(s)", self.edits.len()));
                    if ui.button("Stop watching").clicked() {
                        self.edits.clear();
                    }
                }
            });
        });
        egui::CentralPanel::default().frame(egui::Frame::new().fill(bg())).show(ui, |ui| {
            if self.queue.items.is_empty() {
                ui.centered_and_justified(|ui| ui.label(RichText::new("No transfers").color(muted())));
                return;
            }
            let mut any_active = false;
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                for t in self.queue.items.iter().rev() {
                    let status = t.status();
                    any_active |= t.is_active();
                    let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 64.0), Sense::click());
                    let selected = self.selected_transfer == Some(t.id);
                    let p = ui.painter();
                    if selected {
                        p.rect_filled(rect, CornerRadius::ZERO, select_bg());
                    } else if resp.hovered() {
                        p.rect_filled(rect, CornerRadius::ZERO, hover_bg());
                    }
                    p.line_segment([rect.left_bottom(), rect.right_bottom()], Stroke::new(1.0, line()));
                    let acol = if t.job.is_upload() { success() } else { accent() };
                    let ir = egui::Rect::from_center_size(rect.min + Vec2::new(20.0, 32.0), Vec2::splat(24.0));
                    icons::paint(p, ir, if t.job.is_upload() { Icon::Upload } else { Icon::Download }, acol);
                    let x = rect.min.x + 40.0;
                    let w = rect.width() - 52.0;
                    p.text(egui::pos2(x, rect.min.y + 6.0), egui::Align2::LEFT_TOP, t.job.label(), egui::FontId::proportional(13.5), text());
                    p.text(egui::pos2(x, rect.min.y + 23.0), egui::Align2::LEFT_TOP, t.job.detail(), egui::FontId::proportional(10.5), muted());
                    let done = t.progress.done.load(Ordering::Relaxed);
                    let total = t.progress.total.load(Ordering::Relaxed);
                    let frac = match status {
                        Status::Done => 1.0,
                        _ if total > 0 => (done as f32 / total as f32).min(1.0),
                        _ => 0.0,
                    };
                    let bar = egui::Rect::from_min_size(egui::pos2(x, rect.min.y + 38.0), Vec2::new(w, 6.0));
                    p.rect_filled(bar, CornerRadius::same(3), track());
                    let col = match status {
                        Status::Failed(_) => error(),
                        Status::Cancelled => Color32::from_gray(150),
                        Status::Done => success(),
                        _ => accent(),
                    };
                    let mut fill = bar;
                    fill.set_width(bar.width() * frac);
                    p.rect_filled(fill, CornerRadius::same(3), col);
                    let files_total = *t.files_total.lock().unwrap();
                    let files_done = *t.files_done.lock().unwrap();
                    let files = if files_total > 1 { format!(" · {files_done} of {files_total} files") } else { String::new() };
                    let text = match &status {
                        Status::Queued => "Waiting…".to_string(),
                        Status::Running => format!("{} of {} ({}/s){files}", fmt_size(done), if total > 0 { fmt_size(total) } else { "?".into() }, fmt_size(t.speed() as u64)),
                        Status::Done => format!("{} complete · {}{files}", if t.job.is_upload() { "Upload" } else { "Download" }, fmt_size(done)),
                        Status::Cancelled => "Cancelled".to_string(),
                        Status::Failed(e) => format!("Failed: {}", first_line(e)),
                    };
                    let tcol = if matches!(status, Status::Failed(_)) { error() } else { muted() };
                    p.text(egui::pos2(x, rect.min.y + 48.0), egui::Align2::LEFT_TOP, text, egui::FontId::proportional(11.0), tcol);
                    if resp.clicked() {
                        self.selected_transfer = Some(t.id);
                    }
                    if let Status::Failed(e) = &status {
                        resp.on_hover_text(e);
                    }
                }
            });
            if any_active {
                ctx.request_repaint_after(Duration::from_millis(250));
            }
        });
    }

    /// Stop everything so the process can't outlive the main window.
    fn shutdown(&mut self) {
        dbg_log("shutdown: start");
        for t in &self.queue.items {
            t.progress.cancel.store(true, Ordering::Relaxed);
        }
        // The window closes right away; main() then gives the stopped transfers a moment
        // to delete their partial files before the process exits.
        self.transfers_open = false;
        self.edits.clear();
        self.session = None;
        // Safety net: if the window system doesn't let the event loop finish, end anyway.
        std::thread::spawn(|| {
            std::thread::sleep(Duration::from_secs(6));
            std::process::exit(0);
        });
    }

    /// Run a transfer again on the same server it originally used (not whatever is connected now).
    fn retry(&mut self, id: u64) {
        let Some(t) = self.queue.items.iter().find(|t| t.id == id).cloned() else { return };
        self.queue.items.retain(|x| x.id != id);
        self.queue_job_on(t.remote.clone(), t.job.clone(), None);
        self.selected_transfer = self.queue.items.last().map(|t| t.id);
    }

    fn keyboard(&mut self, ctx: &egui::Context, acts: &mut Vec<Action>) {
        // Track Ctrl and V for Ctrl+V detection (see below), whatever has focus.
        let mut v_shortcut = false;
        ctx.input(|i| {
            if i.modifiers.command || i.modifiers.ctrl {
                self.ctrl_seen = Some(Instant::now());
            }
            for e in &i.events {
                match e {
                    egui::Event::Key { key: Key::V, pressed: true, .. } => self.v_plain = true,
                    egui::Event::Key { key: Key::V, pressed: false, .. } => {
                        // The press of a clipboard shortcut is swallowed by the window layer;
                        // only its release arrives, often after Ctrl was already let go.
                        let ctrl_recent = self.ctrl_seen.is_some_and(|t| t.elapsed() < Duration::from_secs(1));
                        v_shortcut = !self.v_plain && ctrl_recent;
                        self.v_plain = false;
                    }
                    _ => {}
                }
            }
        });
        if self.modal_open() || ctx.egui_wants_keyboard_input() || self.view != View::Browser || self.session.is_none() {
            return;
        }
        let sel = self.selected_entries();
        // Esc closes popups, windows and drags first; only then does it cancel a pending cut.
        let esc_busy = egui::Popup::is_any_open(ctx) || self.drag_items.is_some() || self.info_dlg.is_some() || self.prefs_open || self.about_open;
        ctx.input(|i| {
            if i.key_pressed(Key::F5) || (i.modifiers.command && i.key_pressed(Key::R)) {
                acts.push(Action::Refresh);
            }
            if i.key_pressed(Key::Delete) && !sel.is_empty() {
                acts.push(Action::Delete(sel.clone()));
            }
            if i.key_pressed(Key::Backspace) || (i.modifiers.alt && i.key_pressed(Key::ArrowUp)) {
                acts.push(Action::Up);
            }
            if i.modifiers.alt && i.key_pressed(Key::ArrowLeft) {
                acts.push(Action::Back);
            }
            if i.modifiers.alt && i.key_pressed(Key::ArrowRight) {
                acts.push(Action::Forward);
            }
            if i.key_pressed(Key::Enter) && sel.len() == 1 {
                acts.push(Action::Open(sel[0].clone()));
            }
            if i.key_pressed(Key::F2) && sel.len() == 1 {
                acts.push(Action::Rename(sel[0].clone()));
            }
            // Ctrl+X / Ctrl+V arrive as Cut / Paste events, not as key presses.
            let cut = i.events.iter().any(|e| matches!(e, egui::Event::Cut)) || (i.modifiers.command && i.key_pressed(Key::X));
            // With an empty system clipboard no Paste event is sent at all, so the release of
            // Ctrl+V counts too. Pasting twice is harmless: the first paste uses up the cut items.
            let paste = v_shortcut || i.events.iter().any(|e| matches!(e, egui::Event::Paste(_) | egui::Event::PasteImage(_)));
            if cut && !sel.is_empty() {
                acts.push(Action::Cut(sel.clone()));
            }
            if paste {
                if let Some(s) = &self.session {
                    acts.push(Action::Paste(s.cwd.clone()));
                }
            }
            if i.key_pressed(Key::Escape) && self.clipboard.is_some() && !esc_busy {
                acts.push(Action::Cut(Vec::new())); // cancel a pending cut
            }
            if i.modifiers.command && i.key_pressed(Key::A) {
                acts.push(Action::SelectAll);
            }
            if i.modifiers.command && i.modifiers.shift && i.key_pressed(Key::N) {
                acts.push(Action::NewFolder);
            }
            if i.modifiers.command && i.key_pressed(Key::I) && sel.len() == 1 {
                acts.push(Action::Info(sel[0].clone()));
            }
        });
    }
}

impl eframe::App for CyberTuxApp {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = &ui.ctx().clone();
        // Light/dark can change with the system theme: pick this frame's palette.
        icons::pal::set_dark(ctx.theme() == egui::Theme::Dark);
        // Closing the main window (X button, Alt+F4, taskbar, File > Exit) quits the whole
        // app: the Transfers window goes with it and running transfers are stopped.
        if ctx.input(|i| i.viewport().close_requested()) {
            dbg_log(&format!("close requested (quitting={}, active={})", self.quitting, self.queue.active_count()));
            if self.quitting || self.queue.active_count() == 0 {
                self.shutdown();
                return;
            }
            // Transfers are running: ask first instead of silently stopping them.
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.quit_confirm = true;
        }
        self.handle_events();
        self.poll_edits();
        let mut acts: Vec<Action> = std::mem::take(&mut self.pending_actions);
        // Shortcuts first, against last frame's state: an Enter that closes a dialog or
        // leaves a text field must not also open the selected file.
        self.keyboard(ctx, &mut acts);

        // Files and folders dragged in from the desktop (Nemo, Dolphin, …): upload into the
        // folder row under the pointer, or into the current folder.
        let hovering = ctx.input(|i| !i.raw.hovered_files.is_empty());
        let dropped = ctx.input(|i| i.raw.dropped_files.clone());
        let in_browser = self.session.is_some() && self.view == View::Browser;
        self.drop_hover = None;
        if in_browser && (hovering || !dropped.is_empty()) {
            if let Some((x, y)) = crate::dnd::pointer_pos(frame) {
                let ppp = ctx.pixels_per_point();
                let pos = egui::pos2(x / ppp, y / ppp);
                self.drop_hover = self.drop_targets.iter().find(|(r, _)| r.contains(pos)).map(|(_, p)| p.clone());
            }
            if hovering {
                // The pointer doesn't send events during a drag: keep polling it.
                ctx.request_repaint_after(Duration::from_millis(40));
            }
        }
        if !dropped.is_empty() {
            if let Some(s) = &self.session {
                let files: Vec<PathBuf> = dropped.into_iter().map(|f| f.path().to_path_buf()).filter(|p| !p.as_os_str().is_empty()).collect();
                let dir = self.drop_hover.take().unwrap_or_else(|| s.cwd.clone());
                if !files.is_empty() {
                    self.status = format!("Uploading {} item(s) to {dir}", files.len());
                    self.upload(files, dir);
                }
            }
            self.drop_hover = None;
        }

        egui::Panel::top("menubar").frame(egui::Frame::new().fill(bg()).inner_margin(egui::Margin::symmetric(4, 2))).show(ui, |ui| {
            self.menu_bar(ui, &mut acts);
        });
        egui::Panel::top("toolbar")
            .frame(egui::Frame::new().fill(toolbar_bg()).inner_margin(egui::Margin::symmetric(6, 4)).stroke(Stroke::new(1.0, border())))
            .show(ui, |ui| {
                self.toolbar(ui, &mut acts);
            });
        egui::Panel::top("pathbar")
            .frame(egui::Frame::new().fill(bg()).inner_margin(egui::Margin::symmetric(6, 4)))
            .show(ui, |ui| {
                self.path_bar(ui, &mut acts);
            });
        egui::Panel::bottom("statusbar")
            .frame(egui::Frame::new().fill(toolbar_bg()).inner_margin(egui::Margin::symmetric(8, 3)).stroke(Stroke::new(1.0, border())))
            .show(ui, |ui| {
                self.status_bar(ui);
            });
        egui::CentralPanel::default().frame(egui::Frame::new().fill(bg())).show(ui, |ui| {
            match self.view {
                View::Bookmarks => self.bookmark_list(ui, &mut acts, false),
                View::History => self.bookmark_list(ui, &mut acts, true),
                View::Browser => self.browser(ui, &mut acts),
            }
            // Drop hint while dragging files over the window.
            if self.session.is_some() && self.view == View::Browser && ctx.input(|i| !i.raw.hovered_files.is_empty()) {
                let r = ui.max_rect();
                ui.painter().rect_stroke(r.shrink(2.0), CornerRadius::same(4), Stroke::new(2.0, accent()), egui::StrokeKind::Inside);
                let target = match &self.drop_hover {
                    Some(p) => format!("Drop to upload into “{}”", file_name(p)),
                    None => format!("Drop to upload to {}", self.session.as_ref().map(|s| s.cwd.clone()).unwrap_or_default()),
                };
                let font = egui::FontId::proportional(14.0);
                let galley = ui.painter().layout_no_wrap(target, font, Color32::WHITE);
                let pill = egui::Rect::from_center_size(egui::pos2(r.center().x, r.max.y - 28.0), galley.size() + Vec2::new(28.0, 14.0));
                ui.painter().rect_filled(pill, CornerRadius::same(14), accent());
                ui.painter().galley(pill.center() - galley.size() / 2.0, galley, Color32::WHITE);
            }
        });

        self.dialogs(ctx, &mut acts);
        self.transfers_window(ctx);

        for a in acts {
            self.apply(a);
        }
        if self.connecting.is_some() || self.queue.active_count() > 0 {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
    }
}

// ---------------------------------------------------------------------- widgets & helpers

/// The shared connection form (Open Connection dialog and Bookmark editor), laid out like
/// Cyberduck's: Protocol, URL, Server/Port, credentials, then More Options with Path.
/// Returns true when the user clicked "Choose…" for a key file.
fn connection_form(ui: &mut egui::Ui, bm: &mut Bookmark, password: &mut String, anonymous: &mut bool, editor: bool, more: &mut bool) -> bool {
    let mut pick = false;
    let sfx = if editor { "e" } else { "c" };
    let url_id = ui.make_persistent_id(("conn_url", sfx));
    egui::Grid::new(("form", sfx)).num_columns(2).spacing([8.0, 6.0]).min_col_width(110.0).show(ui, |ui| {
        ui.label("Protocol");
        let before = bm.protocol;
        egui::ComboBox::from_id_salt(("proto", sfx))
            .width(300.0)
            .selected_text(bm.protocol.label())
            .show_ui(ui, |ui| {
                for p in Protocol::ALL {
                    ui.selectable_value(&mut bm.protocol, p, p.label());
                }
            });
        if bm.protocol != before {
            if bm.port == 0 || bm.port == before.default_port() {
                bm.port = bm.protocol.default_port();
            }
            // Swap the default server when switching between cloud services.
            let old_default = crate::cloud::default_host(before);
            if bm.host.trim().is_empty() || (!old_default.is_empty() && bm.host == old_default) {
                bm.host = crate::cloud::default_host(bm.protocol).to_string();
            }
        }
        ui.end_row();

        // Editable URL: shows the connection as a link, and pasting a URL fills in the form.
        ui.label("URL");
        let mut text: String = ui.data(|d| d.get_temp(url_id)).unwrap_or_default();
        let r = ui.add(TextEdit::singleline(&mut text).id(url_id.with("edit")).hint_text("Paste a URL to fill in the fields").desired_width(300.0).text_color(accent()));
        if r.has_focus() {
            ui.data_mut(|d| d.insert_temp(url_id, text.clone()));
        } else {
            if r.lost_focus() && text.trim() != bm.url() {
                if let Some((parsed, pw)) = parse_url_secret(&text, Some(bm.protocol)) {
                    if let Some(pw) = pw {
                        *password = pw;
                    }
                    bm.protocol = parsed.protocol;
                    bm.host = parsed.host;
                    bm.port = parsed.port;
                    if !parsed.username.is_empty() {
                        bm.username = parsed.username;
                    }
                    bm.path = parsed.path;
                    if !parsed.region.is_empty() {
                        bm.region = parsed.region;
                    }
                    *more = *more || !bm.path.is_empty();
                }
            }
            ui.data_mut(|d| d.insert_temp(url_id, bm.url()));
        }
        ui.end_row();

        let cloud = bm.protocol.is_cloud();
        ui.label("Server");
        ui.horizontal(|ui| {
            let hint = match bm.protocol {
                Protocol::AzureBlob => "<account>.blob.core.windows.net",
                Protocol::S3 => "s3.amazonaws.com",
                _ => "example.com",
            };
            ui.add(TextEdit::singleline(&mut bm.host).hint_text(hint).desired_width(196.0));
            ui.label("Port");
            let mut port = bm.port.to_string();
            if ui.add(TextEdit::singleline(&mut port).desired_width(48.0)).changed() {
                bm.port = port.trim().parse().unwrap_or(0);
            }
        });
        ui.end_row();

        let ftp = matches!(bm.protocol, Protocol::Ftp | Protocol::Ftps);
        ui.label(bm.protocol.user_label());
        if bm.protocol == Protocol::Gcs {
            ui.horizontal(|ui| {
                ui.add(TextEdit::singleline(&mut bm.username).hint_text("~/key.json (optional)").desired_width(226.0));
                if ui.button("Choose…").clicked() {
                    pick = true;
                }
            });
        } else {
            ui.add_enabled(!*anonymous, TextEdit::singleline(&mut bm.username).desired_width(300.0));
        }
        ui.end_row();

        let sftp = bm.protocol == Protocol::Sftp;
        if sftp {
            ui.label("Login with");
            egui::ComboBox::from_id_salt(("auth", sfx))
                .width(300.0)
                .selected_text(bm.ssh_auth.label())
                .show_ui(ui, |ui| {
                    for a in [SshAuth::Password, SshAuth::PrivateKey, SshAuth::Agent] {
                        ui.selectable_value(&mut bm.ssh_auth, a, a.label());
                    }
                });
            ui.end_row();
        }
        if sftp && bm.ssh_auth == SshAuth::PrivateKey {
            ui.label("SSH Private Key");
            ui.horizontal(|ui| {
                ui.add(TextEdit::singleline(&mut bm.key_path).hint_text("~/.ssh/id_ed25519").desired_width(226.0));
                if ui.button("Choose…").clicked() {
                    pick = true;
                }
            });
            ui.end_row();
        }
        let show_secret = !(sftp && bm.ssh_auth == SshAuth::Agent) && !*anonymous;
        if show_secret {
            let label = if sftp && bm.ssh_auth == SshAuth::PrivateKey { "Key passphrase" } else { bm.protocol.secret_label() };
            ui.label(label);
            ui.add(TextEdit::singleline(password).password(true).hint_text(if bm.protocol == Protocol::Gcs { "optional" } else { "" }).desired_width(300.0));
            ui.end_row();
        }
        if ftp {
            ui.label("");
            ui.checkbox(anonymous, "Anonymous Login");
            ui.end_row();
        }
        if cloud && bm.path.trim_matches('/').is_empty() {
            ui.label("");
            ui.label(RichText::new(format!("After connecting you'll see all your {}s as folders.", if bm.protocol == Protocol::AzureBlob { "container" } else { "bucket" })).small().color(muted()));
            ui.end_row();
        }
    });
    let r = egui::CollapsingHeader::new("More Options").id_salt(("more", sfx)).open(Some(*more)).show(ui, |ui| {
        egui::Grid::new(("more_g", sfx)).num_columns(2).spacing([8.0, 6.0]).min_col_width(110.0).show(ui, |ui| {
            let cloud = bm.protocol.is_cloud();
            ui.label("Path");
            ui.add(TextEdit::singleline(&mut bm.path).hint_text(if cloud { "/bucket/folder (optional)" } else { "/" }).desired_width(300.0));
            ui.end_row();
            if cloud {
                ui.label("");
                ui.label(RichText::new(format!("The first folder is the {}.", if bm.protocol == Protocol::AzureBlob { "container" } else { "bucket" })).small().color(muted()));
                ui.end_row();
            }
            if bm.protocol == Protocol::S3 {
                ui.label("Region");
                ui.add(TextEdit::singleline(&mut bm.region).hint_text("automatic").desired_width(300.0));
                ui.end_row();
            }
            if bm.protocol == Protocol::Gcs {
                ui.label("Project ID");
                ui.add(TextEdit::singleline(&mut bm.project).hint_text("from the JSON key file").desired_width(300.0));
                ui.end_row();
            }
            if matches!(bm.protocol, Protocol::Ftps | Protocol::WebDavs) {
                ui.label("");
                ui.checkbox(&mut bm.accept_invalid_certs, "Accept untrusted (self-signed) certificates");
                ui.end_row();
            }
        });
    });
    if r.header_response.clicked() {
        *more = !*more;
    }
    pick
}

fn pick_key(send: impl Fn(Event) + Send + 'static) {
    std::thread::spawn(move || {
        let mut d = rfd::FileDialog::new().set_title("Choose SSH Private Key");
        if let Some(b) = directories::BaseDirs::new() {
            d = d.set_directory(b.home_dir().join(".ssh"));
        }
        if let Some(p) = d.pick_file() {
            send(Event::PickedKey(p));
        }
    });
}

/// A Windows-ribbon-style toolbar button: big icon above a small label.
/// A label ending in " ▾" gets a drop-down caret instead.
fn tool_button(ui: &mut egui::Ui, icon: Icon, label: &str, enabled: bool) -> egui::Response {
    let (label, dropdown) = match label.strip_suffix(" ▾") {
        Some(l) => (l, true),
        None => (label, false),
    };
    let font = egui::FontId::proportional(11.5);
    let label_w = ui.fonts_mut(|f| f.layout_no_wrap(label.to_string(), font.clone(), Color32::BLACK).size().x) + if dropdown { 10.0 } else { 0.0 };
    let size = Vec2::new((label_w + 16.0).max(58.0), 52.0);
    let (rect, resp) = ui.allocate_exact_size(size, if enabled { Sense::click() } else { Sense::hover() });
    let p = ui.painter();
    if enabled && resp.hovered() {
        p.rect(rect, CornerRadius::same(3), hover_bg(), Stroke::new(1.0, hover_stroke()), egui::StrokeKind::Inside);
    }
    let col = if enabled { text() } else { disabled() };
    let icol = if enabled { accent() } else { disabled() };
    let ir = egui::Rect::from_center_size(rect.center_top() + Vec2::new(0.0, 18.0), Vec2::splat(24.0));
    icons::paint(p, ir, icon, icol);
    let lc = rect.center_bottom() - Vec2::new(if dropdown { 5.0 } else { 0.0 }, 10.0);
    let galley = p.layout_no_wrap(label.to_string(), font, col);
    let lr = egui::Rect::from_center_size(lc, galley.size());
    p.galley(lr.min, galley, col);
    if dropdown {
        let cr = egui::Rect::from_center_size(egui::pos2(lr.max.x + 6.0, lc.y), Vec2::splat(9.0));
        icons::paint(p, cr, Icon::Caret, col);
    }
    resp
}

fn apply_style(ctx: &egui::Context, pref: store::Appearance) {
    for theme in [egui::Theme::Light, egui::Theme::Dark] {
        let dark = theme == egui::Theme::Dark;
        icons::pal::set_dark(dark);
        ctx.style_mut_of(theme, |s| {
            s.visuals.selection.bg_fill = select_bg();
            s.visuals.selection.stroke = Stroke::new(1.0, text());
            s.visuals.hyperlink_color = accent();
            s.visuals.panel_fill = bg();
            s.visuals.window_fill = if dark { Color32::from_rgb(0x2b, 0x2b, 0x2b) } else { Color32::from_rgb(0xf9, 0xf9, 0xf9) };
            s.visuals.extreme_bg_color = if dark { Color32::from_rgb(0x18, 0x18, 0x18) } else { Color32::WHITE };
            s.visuals.faint_bg_color = if dark { Color32::from_gray(0x26) } else { Color32::from_gray(248) };
            s.visuals.widgets.hovered.weak_bg_fill = hover_bg();
            s.visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, hover_stroke());
            s.visuals.widgets.inactive.weak_bg_fill = if dark { Color32::from_gray(0x37) } else { Color32::from_rgb(0xfd, 0xfd, 0xfd) };
            s.visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, if dark { Color32::from_gray(0x50) } else { Color32::from_gray(205) });
            s.visuals.widgets.active.weak_bg_fill = select_bg();
            if dark {
                // egui's dark text is quite dim; file names should read clearly.
                s.visuals.widgets.noninteractive.fg_stroke.color = Color32::from_gray(0xdc);
                s.visuals.widgets.inactive.fg_stroke.color = Color32::from_gray(0xe6);
            }
            s.visuals.window_corner_radius = CornerRadius::same(6);
            s.visuals.menu_corner_radius = CornerRadius::same(4);
            for w in [&mut s.visuals.widgets.inactive, &mut s.visuals.widgets.hovered, &mut s.visuals.widgets.active, &mut s.visuals.widgets.noninteractive] {
                w.corner_radius = CornerRadius::same(3);
            }
            s.spacing.button_padding = Vec2::new(8.0, 4.0);
            s.spacing.interact_size.y = 24.0;
            // File-manager behaviour: clicks on rows select rows, not label text.
            s.interaction.selectable_labels = false;
        });
    }
    ctx.set_theme(match pref {
        store::Appearance::System => egui::ThemePreference::System,
        store::Appearance::Light => egui::ThemePreference::Light,
        store::Appearance::Dark => egui::ThemePreference::Dark,
    });
    icons::pal::set_dark(ctx.theme() == egui::Theme::Dark);
}

fn entry_url(bm: &Bookmark, path: &str) -> String {
    let mut b = bm.clone();
    b.path = path.to_string();
    b.url()
}

fn protocol_color(p: Protocol) -> Color32 {
    match p {
        Protocol::Sftp => Color32::from_rgb(0x3b, 0x4a, 0x63),
        Protocol::Ftp | Protocol::Ftps => Color32::from_rgb(0x2b, 0x6c, 0xb0),
        Protocol::WebDav | Protocol::WebDavs => Color32::from_rgb(0x6b, 0x46, 0xc1),
        Protocol::S3 => Color32::from_rgb(0xdd, 0x6b, 0x20),
        Protocol::AzureBlob => Color32::from_rgb(0x00, 0x78, 0xd4),
        Protocol::Gcs => Color32::from_rgb(0x34, 0xa8, 0x53),
        Protocol::B2 => Color32::from_rgb(0xe5, 0x3e, 0x3e),
    }
}

fn local_target(job: &Job) -> Option<PathBuf> {
    match job {
        Job::Download { remote, local_dir, exact, .. } => Some(exact.clone().unwrap_or_else(|| local_dir.join(local_name(&file_name(remote))))),
        Job::Upload { local, .. } => Some(local.clone()),
    }
}

fn open_path(p: &std::path::Path) {
    #[cfg(windows)]
    {
        // ShellExecute opens the file with its associated program, like a double-click.
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::UI::Shell::ShellExecuteW;
        use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
        let wide = |s: &std::ffi::OsStr| s.encode_wide().chain(std::iter::once(0)).collect::<Vec<u16>>();
        let verb = wide(std::ffi::OsStr::new("open"));
        let file = wide(p.as_os_str());
        unsafe {
            ShellExecuteW(std::ptr::null_mut(), verb.as_ptr(), file.as_ptr(), std::ptr::null(), std::ptr::null(), SW_SHOWNORMAL);
        }
    }
    #[cfg(not(windows))]
    {
        let _ = std::process::Command::new("xdg-open").arg(p).spawn();
    }
}

fn is_auth_error(low: &str) -> bool {
    let words = ["authentication failed", "permissiondenied", "permission denied", "unauthorized", "forbidden", "login incorrect", "access denied", "invalidaccesskeyid", "signaturedoesnotmatch", "bad_auth_token"];
    // Status codes only count as whole numbers ("530 Login incorrect", not "host:15301").
    words.iter().any(|k| low.contains(k)) || ["530", "401", "403"].iter().any(|c| has_number(low, c))
}

fn has_number(s: &str, n: &str) -> bool {
    s.match_indices(n).any(|(i, _)| {
        let before = s[..i].chars().next_back();
        let after = s[i + n.len()..].chars().next();
        !before.is_some_and(|c| c.is_ascii_alphanumeric() || c == ':' || c == '.' || c == '-') && !after.is_some_and(|c| c.is_ascii_alphanumeric() || c == '.')
    })
}

fn is_connection_error(low: &str) -> bool {
    ["channel", "closed", "broken pipe", "reset", "disconnect", "timed out", "timeout", "eof", "not connected", "send error"].iter().any(|k| low.contains(k))
}

fn first_line(s: &str) -> String {
    let l = s.lines().next().unwrap_or("");
    if l.chars().count() > 140 { format!("{}…", l.chars().take(140).collect::<String>()) } else { l.to_string() }
}

fn fmt_size(n: u64) -> String {
    humansize::format_size(n, humansize::DECIMAL)
}

fn fmt_time(t: i64) -> String {
    use chrono::{Local, TimeZone};
    match Local.timestamp_opt(t, 0) {
        chrono::LocalResult::Single(d) => d.format("%d/%m/%Y %H:%M").to_string(),
        _ => String::new(),
    }
}

fn fmt_perms(p: u32, dir: bool) -> String {
    let mut s = String::with_capacity(10);
    s.push(if dir { 'd' } else { '-' });
    for shift in [6, 3, 0] {
        let b = (p >> shift) & 7;
        s.push(if b & 4 != 0 { 'r' } else { '-' });
        s.push(if b & 2 != 0 { 'w' } else { '-' });
        s.push(if b & 1 != 0 { 'x' } else { '-' });
    }
    s
}

fn ext(name: &str) -> String {
    name.rsplit_once('.').map(|(_, e)| e.to_lowercase()).unwrap_or_default()
}

fn kind_of(name: &str) -> String {
    let e = ext(name);
    if e.is_empty() { "Document".into() } else { format!("{} file", e.to_uppercase()) }
}

/// Natural sort: "file2" before "file10", case-insensitive.
fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let (mut ai, mut bi) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (ai.peek().copied(), bi.peek().copied()) {
            (None, None) => return std::cmp::Ordering::Equal,
            (None, _) => return std::cmp::Ordering::Less,
            (_, None) => return std::cmp::Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let mut na = String::new();
                while let Some(c) = ai.peek().copied().filter(|c| c.is_ascii_digit()) {
                    na.push(c);
                    ai.next();
                }
                let mut nb = String::new();
                while let Some(c) = bi.peek().copied().filter(|c| c.is_ascii_digit()) {
                    nb.push(c);
                    bi.next();
                }
                let o = na.trim_start_matches('0').len().cmp(&nb.trim_start_matches('0').len()).then(na.trim_start_matches('0').cmp(nb.trim_start_matches('0')));
                if o != std::cmp::Ordering::Equal {
                    return o;
                }
            }
            (Some(x), Some(y)) => {
                let o = x.to_lowercase().cmp(y.to_lowercase());
                if o != std::cmp::Ordering::Equal {
                    return o;
                }
                ai.next();
                bi.next();
            }
        }
    }
}

/// Timestamped debug output, enabled with CYBERTUX_DEBUG=1.
pub fn dbg_log(msg: &str) {
    if std::env::var_os("CYBERTUX_DEBUG").is_some() {
        eprintln!("[{}] {msg}", chrono::Local::now().format("%H:%M:%S%.3f"));
    }
}
