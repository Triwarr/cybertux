//! The CyberTux user interface, laid out like the Windows Cyberduck client:
//! menu bar, big-icon toolbar, path bar with Bookmarks/History toggles and
//! search, the file browser, a status bar and a separate Transfers window.

mod browser;
mod changelog_ui;
mod dialogs;
mod edit;
mod exists_ui;
mod future;
mod import_ui;
mod local_pane;
mod menus;
mod nav;
mod out;
mod queue_ui;
mod sync_ui;
mod tabs;
mod terminal;
mod unfinished_ui;
mod update_ui;
mod warehouse;
mod widgets;
mod windows;

use crate::icon;
use crate::icons::{self, Icon};
use crate::limits;
use crate::model::*;
use crate::net::is_connection_error;
use crate::remote::{subfolders, Remote, SharedRemote};
use crate::sftp::HostKeyIssue;
use crate::store::{self, OverwriteMode, Settings};
use crate::sync;
use crate::transfers::{CopyJob, Job, Kind, Notify, Queue, RelayJob, Request, Status, SyncJob, Transfer};
use changelog_ui::Changelog;
use local_pane::{LocalEntry, LocalPane};
use edit::{clean_old_copies, EditWatch};
use nav::{name_field, Clip, Keys};
use sync_ui::SyncDialog;
use tabs::Tab;
use update_ui::{News, Updates};
use widgets::*;
use windows::window_id;
use egui::{
    Align, Color32, CornerRadius, Id, Key, Layout, Modal, RichText, Sense, Stroke, TextEdit,
    TextureHandle, Vec2, ViewportBuilder, ViewportId,
};
use egui_extras::{Column, TableBuilder};
use russh::keys::PublicKey;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant, SystemTime};
use uuid::Uuid;

// Windows-like palette.
use crate::icons::pal::*;

/// An error, with what the window has to know about it.
#[derive(Debug, Clone)]
struct Problem {
    text: String,
    /// The connection is gone: offer to reconnect.
    lost: bool,
}

impl From<anyhow::Error> for Problem {
    fn from(e: anyhow::Error) -> Problem {
        Problem { lost: is_connection_error(&e), text: crate::net::plain(&e) }
    }
}

/// Why connecting failed, as far as the user can do something about it.
enum Refusal {
    /// The username or password isn't right.
    Login,
    /// The private key needs a passphrase, or another one.
    Passphrase,
    HostKey(HostKeyIssue),
    /// A password for something else than the server itself.
    Extra(crate::ssh::NeedsPassword),
    Other,
}

impl Refusal {
    fn of(e: &anyhow::Error) -> Refusal {
        match e.downcast_ref::<HostKeyIssue>() {
            Some(i) => Refusal::HostKey(i.clone()),
            None if e.chain().any(|c| c.is::<crate::ssh::NeedsPassword>()) => Refusal::Extra(e.chain().find_map(|c| c.downcast_ref()).cloned().unwrap()),
            None if e.chain().any(|c| c.is::<crate::net::KeyLocked>()) => Refusal::Passphrase,
            None if crate::net::is_login_error(e) => Refusal::Login,
            None => Refusal::Other,
        }
    }
}

/// What to log in with.
#[derive(Clone, Default)]
struct Login {
    secret: Option<String>,
    /// It came from the system keyring, where it was kept for this same bookmark.
    kept: bool,
    /// It was typed in the login window, maybe together with another username.
    asked: bool,
}

enum Event {
    /// What the system keyring had (it can ask the user something first).
    SecretFound { gen: u64, bm: Bookmark, login: Login },
    EditorSecret { id: Uuid, secret: String },
    Connected { gen: u64, bm: Bookmark, remote: SharedRemote, start: String, login: Login },
    ConnectFailed { gen: u64, bm: Bookmark, login: Login, error: Problem, why: Refusal },
    Listed { gen: u64, dir: String, result: Result<Vec<RemoteEntry>, Problem> },
    /// `was`: what was selected when it started.
    OpDone { remote: SharedRemote, result: Result<String, Problem>, select: Vec<String>, was: Arc<HashSet<String>>, told: Option<(String, future::Undo)> },
    /// These can't be put back after deleting them: ask.
    AskDelete(SharedRemote, Vec<RemoteEntry>),
    /// Files were moved on this computer: where to, and from.
    MovedHere(String, Vec<(PathBuf, PathBuf)>),
    /// What's in folders on this computer, and the newest files.
    Inside(HashMap<String, Vec<future::look::Kind>>),
    /// For the warehouse: the files in folders on this computer, and in one on a server.
    InsideHere(Vec<(PathBuf, warehouse::Inside)>),
    InsideThere(SharedRemote, String, warehouse::Inside),
    FreeSpace(PathBuf, Option<u64>),
    Fresh(Vec<LocalEntry>),
    /// The permissions of an item were changed, or not.
    ModeSet { id: u64, mode: Option<u32> },
    MoveDone { remote: SharedRemote, result: Result<String, Problem>, moved: HashSet<String>, dest: String, from_clip: bool },
    /// `made`: new items to select, after making copies.
    TransferDone { remote: SharedRemote, noun: &'static str, result: Status, skipped: bool, changed: Option<String>, local: Option<PathBuf>, made: Vec<String>, source: Option<SharedRemote>, id: u64 },
    SignedUrl(Result<String, Problem>),
    EditReady { local: PathBuf, path: String, remote: SharedRemote, mtime: Option<SystemTime> },
    SearchFound { id: u64, items: Vec<RemoteEntry>, folders: usize },
    SearchDone { id: u64, note: Option<String>, error: Option<Problem> },
    SizeDone { id: u64, result: Result<FolderSize, String> },
    LocalListed { gen: u64, dir: PathBuf, result: Result<(Vec<LocalEntry>, local_pane::Stamp), String> },
    LocalDone { result: Result<String, String>, select: Option<PathBuf> },
    /// The local folder changed on disk, or not.
    LocalPolled { gen: u64, changed: bool },
    LocalPlaces(Vec<(String, PathBuf)>),
    PlanReady { id: u64, result: Result<(sync::Plan, sync::LocalScan), String> },
    PickedSyncDir(u64, PathBuf),
    WatchJob { id: u64, items: Vec<sync::Item>, reply: tokio::sync::oneshot::Sender<sync::Outcome> },
    PickedUpload(SharedRemote, Vec<PathBuf>, String),
    PickedDownloadDir(SharedRemote, PathBuf, Vec<RemoteEntry>),
    PickedDownloadFile(SharedRemote, PathBuf, RemoteEntry),
    PickedKey(PathBuf),
    PickedEditor(PathBuf),
    PickedLocal(PathBuf),
    /// Items were dropped on another program.
    TakenOut(SharedRemote, Vec<RemoteEntry>, PathBuf, crate::dragout::Outcome),
    ImportFound(u64, Result<Vec<crate::import::Found>, String>),
    PickedSettingsDir(PathBuf),
    /// Something to show: in the status bar, or (true) as an error.
    Tell(String, bool),
    Update(u64, News),
    Changelog(u64, Result<String, String>),
    /// A file exists already: what should happen?
    Exists(crate::transfers::Question),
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
    Folder,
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
    Bandwidth,
    Connection,
    Update,
}

/// What a name is asked for.
enum NameFor {
    Folder,
    File,
    /// A copy of this item, in the same folder.
    Duplicate(RemoteEntry),
}

struct Session {
    bm: Bookmark,
    remote: SharedRemote,
    cwd: String,
    entries: Vec<RemoteEntry>,
    loading: bool,
    /// The folder that's being listed.
    opening: Option<String>,
    /// Why the current folder couldn't be listed.
    failed: Option<String>,
    back: Vec<String>,
    fwd: Vec<String>,
    selected: Arc<HashSet<String>>,
    /// The item where selecting several started, and the last one used (paths).
    anchor: Option<String>,
    cursor: Option<String>,
    /// Items to select when the list arrives.
    select_next: Vec<String>,
    list_gen: u64,
    /// Results of a search in subfolders, shown instead of the folder's contents.
    search: Option<Search>,
    /// Back/forward stacks before the navigation in flight (restored if it fails).
    nav_undo: Option<(Vec<String>, Vec<String>)>,
}

impl Session {
    /// The folder we're in, or on the way to.
    fn target(&self) -> String {
        self.opening.clone().unwrap_or_else(|| self.cwd.clone())
    }

    /// Before opening another folder: if one is still being opened, forget about that.
    fn start_nav(&mut self) {
        if let Some((back, fwd)) = self.nav_undo.take() {
            (self.back, self.fwd) = (back, fwd);
        }
        self.nav_undo = Some((self.back.clone(), self.fwd.clone()));
    }

    fn unselect(&mut self) {
        self.selected = Arc::default();
        (self.anchor, self.cursor) = (None, None);
    }
}

/// A search in the current folder and everything below it.
struct Search {
    id: u64,
    query: String,
    root: String,
    found: Vec<RemoteEntry>,
    /// Folders looked at so far.
    folders: usize,
    running: bool,
    cancel: Arc<AtomicBool>,
    note: Option<String>,
}

/// Stop looking after this many results.
const MAX_FOUND: usize = 20_000;

/// Result of Info → Calculate.
#[derive(Debug, Clone, Copy, Default)]
struct FolderSize {
    bytes: u64,
    files: usize,
    folders: usize,
    /// Folders that couldn't be opened.
    unreadable: usize,
}

enum Calc {
    No,
    Running { cancel: Arc<AtomicBool>, bytes: Arc<AtomicU64>, files: Arc<AtomicUsize> },
    Done(FolderSize),
    Failed(String),
}

/// What the file list was made from; it's only rebuilt when this changes.
#[derive(PartialEq, Clone)]
struct ListKey {
    version: u64,
    filter: String,
    sort: SortCol,
    asc: bool,
    hidden: bool,
}

struct ConnectDialog {
    bm: Bookmark,
    /// The port as it's typed.
    port: String,
    password: String,
    anonymous: bool,
    more: bool,
    error: Option<String>,
}

struct BookmarkEditor {
    bm: Bookmark,
    port: String,
    password: String,
    /// Still asking the keyring for the password.
    looking: bool,
    /// The keyring has a password for it.
    had: bool,
    anonymous: bool,
    is_new: bool,
    error: Option<String>,
}

impl BookmarkEditor {
    fn new(bm: Bookmark, password: String, is_new: bool) -> Self {
        let anonymous = is_ftp(bm.protocol) && bm.username == "anonymous";
        BookmarkEditor { port: port_text(bm.port), bm, password, looking: false, had: false, anonymous, is_new, error: None }
    }
}

fn is_ftp(p: Protocol) -> bool {
    matches!(p, Protocol::Ftp | Protocol::Ftps)
}

fn port_text(p: u16) -> String {
    if p == 0 { String::new() } else { p.to_string() }
}

struct PwPrompt {
    bm: Bookmark,
    secret: String,
    message: String,
    passphrase: bool,
    focused: bool,
    /// It's for a server in between, or for sudo.
    extra: Option<crate::ssh::Extra>,
    save_extra: bool,
    /// What to log in with on the server itself, once this is known.
    login: Option<Login>,
}

/// What else gets the new permissions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Inside {
    No,
    All,
    Files,
    Folders,
}

struct InfoDialog {
    id: u64,
    remote: SharedRemote,
    /// The first of them.
    entry: RemoteEntry,
    all: Vec<RemoteEntry>,
    inside: Inside,
    mode: u32,
    octal: String,
    /// Changing the permissions is under way.
    applying: bool,
    tab: InfoTab,
    calc: Calc,
}

/// A question about items on a server. It keeps the connection it was asked for: another one
/// can have been made by the time it's answered.
struct About<T> {
    remote: SharedRemote,
    what: T,
}

/// The dialogs and windows that answer to Enter and Esc.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Dlg {
    Connect,
    Login,
    HostKey,
    Create,
    Goto,
    Rename,
    DeleteBookmark,
    Delete,
    LocalName,
    LocalDelete,
    Vanished,
    Exists,
    Quit,
    Error,
    // Windows, which can be behind each other.
    Sync,
    Editor,
    Import,
    Info,
    Prefs,
    About,
    Update,
    Changelog,
}

/// Enter and Esc, as far as they're meant for a dialog.
#[derive(Debug, Clone, Copy, Default)]
struct Press {
    enter: bool,
    esc: bool,
    /// A text field had the focus.
    typing: bool,
}

/// What had the keyboard focus when the user pressed a key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Focus {
    #[default]
    Nowhere,
    Text,
    /// A button, list or checkbox, which reacts to Enter itself.
    Other,
}

/// What the commands in the menus are about. It stays the same while a menu is open, also
/// when the list behind it changes.
#[derive(Clone, Default)]
struct Picked {
    /// Items on the server.
    remote: Arc<Vec<RemoteEntry>>,
    /// Files on this computer.
    local: Arc<Vec<PathBuf>>,
}

/// Where files from another program are being dragged.
#[derive(Debug, Clone, PartialEq)]
enum DropAt {
    /// Where nothing can be uploaded.
    Nowhere,
    Local,
    /// A folder on the server.
    Remote(String),
}

/// Items from a server that are being dragged.
#[derive(Clone)]
struct Dragged {
    items: Arc<Vec<RemoteEntry>>,
    remote: SharedRemote,
    /// How the server is called.
    from: String,
}

enum Action {
    NewTab,
    ShowTab(usize),
    CloseTab(usize),
    /// The next tab, or the one before.
    TurnTab(bool),
    SameInNewTab,
    /// Copy items from another server into a folder on this one.
    CopyFrom(Dragged, String, bool),
    /// Open another window.
    NewBrowser,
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
    DownloadAs(RemoteEntry),
    Upload { folder: bool },
    NewFolder,
    NewFile,
    GotoFolder,
    Rename(RemoteEntry),
    Delete(Vec<RemoteEntry>),
    /// Show what they are, and change their permissions.
    Info(Vec<RemoteEntry>),
    /// A terminal on the server, in this folder.
    Terminal(String),
    LocalTerminal(PathBuf),
    /// Choose the program for editing files.
    PickEditor,
    /// Stop uploading a file (this copy) that's open in an editor.
    StopEdit(PathBuf),
    Edit(RemoteEntry),
    CopyUrl(RemoteEntry),
    /// Copy a link that works without logging in, for this many seconds.
    CopySignedUrl(RemoteEntry, u64),
    NewBookmark,
    EditBookmark(Uuid),
    DuplicateBookmark(Uuid),
    DeleteBookmark(Uuid),
    /// Take over the sites of other programs.
    Import,
    ClearHistory,
    SetView(View),
    ShowTransfers,
    Preferences,
    /// Look for a newer version, or go on with the update.
    Update,
    /// What's new, also in the version that can be downloaded.
    Changelog,
    About,
    SelectAll,
    /// Mark items to be moved with Paste.
    Cut(Vec<RemoteEntry>),
    /// Mark items to be copied with Paste.
    Copy(Vec<RemoteEntry>),
    /// Move the cut items, copy the copied ones or upload copied files into this folder.
    Paste(String),
    /// Copy items into a folder (drag and drop with Ctrl).
    CopyInto(Vec<RemoteEntry>, String),
    /// Make copies in the same folder.
    Duplicate(Vec<RemoteEntry>),
    /// Move items into a folder (drag and drop inside the file list). The flag marks a
    /// Paste, whose cut items stay on the clipboard until they've actually been moved.
    Move(Vec<RemoteEntry>, String, bool),
    /// Search the current folder and its subfolders for what's in the search field.
    Search,
    CloseSearch,
    FocusSearch,
    ShowInFolder(RemoteEntry),
    /// Compare a folder on the server (None: the current one) with a local folder.
    Synchronize(Option<RemoteEntry>),
    StopWatch(u64),
    ToggleLocal,
    DownloadInto(Vec<RemoteEntry>, PathBuf),
    UploadFiles(Vec<PathBuf>, String),
    LocalGo(PathBuf),
    LocalUp,
    LocalRefresh,
    LocalOpen(PathBuf),
    LocalNewFolder,
    LocalRename(PathBuf),
    LocalDelete(Vec<PathBuf>),
    LocalCopy(Vec<PathBuf>),
    LocalPaste,
    LocalMove(Vec<PathBuf>, PathBuf),
    /// Choose another folder on this computer.
    LocalPick,
    SetTheme(store::Theme),
    /// "Welcome to the Future": into the warehouse, or out of it.
    SetHall(bool),
    HallDetail(u8),
    HallMeasure,
    LessMotion(bool),
    LocalSelectAll,
    ToggleHidden,
    /// Go on with transfers from last time.
    ResumeLeftovers(Vec<Uuid>),
    /// Resume (false) or Reload (true: start over) transfers.
    Retry(Vec<u64>, bool),
    RemoveTransfers(Vec<u64>),
    Quit,
}

/// The list, what's selected, and the items that both have.
type Selection = (Arc<Vec<RemoteEntry>>, Arc<HashSet<String>>, Arc<Vec<RemoteEntry>>);

/// Unfinished transfers: id, finished files, whether it runs or failed; and those from last
/// time.
type Noted = (Vec<(u64, usize, bool, bool)>, usize);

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
    /// The tab in front, and all of them: see tabs.rs.
    tab: usize,
    tabs: Vec<Tab>,
    /// Something is done with a tab that isn't really in front.
    behind: bool,
    /// Something is being dragged over this tab, since when.
    tab_wait: Option<(usize, Instant)>,
    title: String,

    session: Option<Session>,
    conn_gen: u64,
    connecting: Option<String>,
    quick: String,
    filter: String,
    bookmark_filter: String,
    /// What's being typed in the path bar.
    typed_path: Option<String>,
    sort: SortCol,
    sort_asc: bool,
    selected_bookmark: Option<Uuid>,
    status: String,
    error: Option<(String, bool)>,

    connect_dlg: Option<ConnectDialog>,
    bm_editor: Option<BookmarkEditor>,
    import_dlg: Option<import_ui::ImportDialog>,
    pw_prompt: Option<PwPrompt>,
    host_prompt: Option<(HostKeyIssue, Bookmark, Login)>,
    rename_dlg: Option<About<(RemoteEntry, String)>>,
    /// Asks for the name of something new, in this folder.
    create_dlg: Option<About<(NameFor, String, String)>>,
    goto_dlg: Option<String>,
    delete_dlg: Option<About<Vec<RemoteEntry>>>,
    bookmark_delete: Option<Bookmark>,
    info_dlg: Option<InfoDialog>,
    prefs_open: bool,
    prefs_tab: PrefsTab,
    about_open: bool,

    queue: Queue,
    transfers_open: bool,
    selected_transfers: HashSet<u64>,
    /// Transfers from last time.
    leftovers: Vec<unfinished_ui::Leftover>,
    /// When unfinished transfers were written down, and which.
    noted: (Instant, Noted),
    /// Which server each connection belongs to.
    servers: Vec<(std::sync::Weak<Remote>, Bookmark)>,
    edits: Vec<EditWatch>,
    last_edit_poll: Instant,
    pending_actions: Vec<Action>,
    /// What was cut or copied, for Paste.
    clipboard: Option<Clip>,
    /// Items being dragged inside the file list.
    drag_items: Option<Dragged>,
    /// Folder the dragged items would be moved into.
    move_hover: Option<String>,
    /// The "Enclosing Folder" button, which also accepts drops (move to the parent folder).
    up_rect: Option<egui::Rect>,
    /// The connection on which a move is running (one at a time).
    moving: Option<SharedRemote>,
    /// Changes on a server (delete, rename, move…) that are under way.
    busy_ops: usize,
    picked: Picked,
    /// Open dialogs, the one in front last.
    stack: Vec<Dlg>,
    /// The dialog that gets the keys pressed in this frame.
    press: (Option<Dlg>, Press),
    focus: Focus,
    keys: Keys,
    /// Rows that fit in the file list, for Page Up/Down.
    page: usize,
    /// Row to scroll to.
    reveal: Option<usize>,
    /// When the files shared with other CyberTux windows last changed.
    stamps: store::Stamps,
    focused: bool,
    transfers_focused: bool,
    /// "Transfers are still running" question shown when closing the window.
    quit_confirm: bool,
    /// The user confirmed quitting.
    quitting: bool,
    /// The error message already on screen (keys pressed before it appeared don't dismiss it).
    error_seen: Option<String>,
    /// Folders with copies of files that were opened or edited, to clean up at the end.
    edit_copies: Vec<PathBuf>,
    /// The settings as they were read or saved last.
    settings_seen: Settings,
    /// Folder rows on screen last frame: (row rect, remote folder path).
    drop_targets: Vec<(egui::Rect, String)>,
    /// Where files from another program are being dragged.
    drop_at: Option<DropAt>,
    /// Events that have to wait for the next frame (see `raw_input_hook`).
    later: HashMap<ViewportId, Vec<egui::Event>>,
    /// The button was pressed with the Control key held.
    #[cfg(target_os = "macos")]
    control_held: bool,

    /// The sorted and filtered file list, and what it was made from.
    shown: std::cell::RefCell<Option<(ListKey, Arc<Vec<RemoteEntry>>)>>,
    /// The selected items that are visible, and what that was made from.
    selection: std::cell::RefCell<Option<Selection>>,
    /// Goes up whenever the listed files change.
    version: u64,
    next_id: u64,
    /// When the message in the status bar was put there by `say`.
    said: Option<Instant>,
    focus_search: bool,
    local: LocalPane,
    /// The local pane was clicked last: shortcuts apply to it.
    local_active: bool,
    /// Area of the server's file list.
    remote_rect: egui::Rect,
    sync_dlg: Option<SyncDialog>,
    watches: Vec<sync::Watch>,
    questions: std::collections::VecDeque<crate::transfers::Question>,
    future: future::Future,
    hall: warehouse::Warehouse,
    /// Items are being dragged out of the window.
    out: Option<out::Out>,
    /// What the next change on a server is called, and how it can be put back.
    undo_next: Option<(String, future::Undo)>,
    updates: Updates,
    changelog: Changelog,
}

impl CyberTuxApp {
    /// `open`: an address to connect to right away.
    pub fn new(cc: &eframe::CreationContext<'_>, rt: tokio::runtime::Handle, open: Option<String>) -> Self {
        let (tx, rx) = mpsc::channel();
        let settings = store::load_settings();
        apply_style(&cc.egui_ctx, settings.appearance, settings.look());
        future::look::install_fonts(&cc.egui_ctx, settings.look() != Look::Classic);
        cc.egui_ctx.set_zoom_factor(settings.text_size.clamp(*store::TEXT_SIZES.start(), *store::TEXT_SIZES.end()));
        limits::UPLOAD.set(settings.limit_up);
        limits::DOWNLOAD.set(settings.limit_down);
        let local = LocalPane::new(&settings.local_dir);
        let logo = cc.egui_ctx.load_texture("logo", icon::logo_image(), egui::TextureOptions::LINEAR);
        let bookmarks = store::load_bookmarks();
        let mut history = store::load_history();
        // Older versions gave a history entry the id of its bookmark, and so its password,
        // also after the bookmark had been changed.
        let shared = |h: &Bookmark| bookmarks.iter().any(|b| b.id == h.id);
        if history.iter().any(shared) {
            history.iter_mut().filter(|h| shared(h)).for_each(|h| h.id = Uuid::new_v4());
            let _ = store::save_history(&history);
        }
        rt.spawn_blocking(crate::resume::clean_old_downloads);
        rt.spawn_blocking(clean_old_copies);
        let view = View::Bookmarks;
        let mut app = Self {
            queue: {
                let _g = rt.enter();
                Queue::new(settings.max_parallel_transfers)
            },
            rt,
            tx,
            rx,
            ctx: cc.egui_ctx.clone(),
            logo,
            settings_seen: settings.clone(),
            settings,
            bookmarks,
            history,
            session_secrets: HashMap::new(),
            view,
            tab: 0,
            tabs: vec![Tab::new(0)],
            behind: false,
            tab_wait: None,
            title: "CyberTux".into(),
            session: None,
            conn_gen: 0,
            connecting: None,
            quick: String::new(),
            filter: String::new(),
            bookmark_filter: String::new(),
            typed_path: None,
            sort: SortCol::Name,
            sort_asc: true,
            selected_bookmark: None,
            status: String::new(),
            error: None,
            connect_dlg: None,
            bm_editor: None,
            import_dlg: None,
            pw_prompt: None,
            host_prompt: None,
            rename_dlg: None,
            create_dlg: None,
            goto_dlg: None,
            delete_dlg: None,
            bookmark_delete: None,
            info_dlg: None,
            prefs_open: false,
            prefs_tab: PrefsTab::General,
            about_open: false,
            transfers_open: false,
            selected_transfers: HashSet::new(),
            leftovers: Vec::new(),
            noted: (Instant::now(), Default::default()),
            servers: Vec::new(),
            edits: Vec::new(),
            last_edit_poll: Instant::now(),
            pending_actions: open.into_iter().map(Action::QuickConnect).collect(),
            error_seen: None,
            clipboard: None,
            drag_items: None,
            move_hover: None,
            up_rect: None,
            moving: None,
            busy_ops: 0,
            picked: Picked::default(),
            stack: Vec::new(),
            press: Default::default(),
            focus: Focus::Nowhere,
            edit_copies: Vec::new(),
            keys: Keys::default(),
            page: 10,
            reveal: None,
            stamps: store::stamps(),
            focused: true,
            transfers_focused: false,
            quit_confirm: false,
            quitting: false,
            drop_targets: Vec::new(),
            drop_at: None,
            later: HashMap::new(),
            #[cfg(target_os = "macos")]
            control_held: false,
            shown: Default::default(),
            selection: Default::default(),
            version: 0,
            next_id: 0,
            said: None,
            focus_search: false,
            local,
            local_active: false,
            remote_rect: egui::Rect::NOTHING,
            sync_dlg: None,
            watches: Vec::new(),
            questions: Default::default(),
            future: future::Future::new(),
            hall: warehouse::Warehouse::new(),
            out: None,
            undo_next: None,
            updates: Updates::default(),
            changelog: Changelog::default(),
        };
        app.find_leftovers();
        app.check_at_start();
        #[cfg(target_os = "macos")]
        crate::mac::started(&cc.egui_ctx);
        app.future.on = app.settings.look() != Look::Classic;
        if app.two_sides() {
            app.local_go(app.local.dir.clone());
        }
        app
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

    /// Like `send`, without redrawing the window for it.
    fn send_quietly(&self) -> impl Fn(Event) + Send + 'static {
        let tx = self.tx.clone();
        move |ev| {
            let _ = tx.send(ev);
        }
    }

    /// The dialogs that are open, in the order they're drawn: the last one is in front.
    fn dialogs_open(&self) -> Vec<Dlg> {
        let all = [
            (self.connect_dlg.is_some(), Dlg::Connect),
            (self.pw_prompt.is_some(), Dlg::Login),
            (self.host_prompt.is_some(), Dlg::HostKey),
            (self.create_dlg.is_some(), Dlg::Create),
            (self.goto_dlg.is_some(), Dlg::Goto),
            (self.rename_dlg.is_some(), Dlg::Rename),
            (self.bookmark_delete.is_some(), Dlg::DeleteBookmark),
            (self.delete_dlg.is_some(), Dlg::Delete),
            (self.local.naming(), Dlg::LocalName),
            (self.local.delete.is_some(), Dlg::LocalDelete),
            (self.vanished().is_some(), Dlg::Vanished),
            (!self.questions.is_empty(), Dlg::Exists),
            (self.quit_confirm, Dlg::Quit),
            (self.error.is_some(), Dlg::Error),
        ];
        all.into_iter().filter(|d| d.0).map(|d| d.1).collect()
    }

    fn windows_open(&self) -> Vec<Dlg> {
        let all = [
            (self.about_open, Dlg::About),
            (self.updates.open, Dlg::Update),
            (self.changelog.open, Dlg::Changelog),
            (self.prefs_open, Dlg::Prefs),
            (self.info_dlg.is_some(), Dlg::Info),
            (self.bm_editor.is_some(), Dlg::Editor),
            (self.import_dlg.is_some(), Dlg::Import),
            (self.sync_dlg.is_some(), Dlg::Sync),
        ];
        all.into_iter().filter(|d| d.0).map(|d| d.1).collect()
    }

    /// Something has to be answered or closed first.
    fn modal_open(&self) -> bool {
        self.sync_dlg.is_some() || self.bm_editor.is_some() || self.import_dlg.is_some() || !self.dialogs_open().is_empty()
    }

    /// Decide at the start of a frame which dialog the keys are for: the one that was in
    /// front when they were pressed. (By the time the dialogs are drawn it's too late: lists
    /// have closed and fields have lost the focus by then.)
    fn take_keys(&mut self, ctx: &egui::Context) {
        let front = match self.stack.last() {
            Some(d) => Some(*d),
            None => {
                let top = ctx.top_layer_id();
                self.windows_open().into_iter().max_by_key(|d| top == Some(egui::LayerId::new(egui::Order::Middle, self.window_of(*d))))
            }
        };
        let menu = egui::Popup::is_any_open(ctx);
        let (enter, esc) = ctx.input(|i| (key(i, Key::Enter), key(i, Key::Escape)));
        self.press = (front, Press { enter: enter && !menu && self.focus != Focus::Other, esc: esc && !menu, typing: self.focus == Focus::Text });
    }

    /// Identifies a window, to know which one is in front.
    fn window_of(&self, d: Dlg) -> Id {
        match (&self.sync_dlg, d) {
            (Some(s), Dlg::Sync) => s.window(),
            _ => window_id(d),
        }
    }

    /// Enter and Esc for this dialog.
    fn press(&self, d: Dlg) -> Press {
        if self.press.0 == Some(d) { self.press.1 } else { Press::default() }
    }

    /// Remember at the end of a frame what the user sees now.
    fn note_front(&mut self, ctx: &egui::Context) {
        let open = self.dialogs_open();
        self.stack.retain(|d| open.contains(d));
        for d in open {
            if !self.stack.contains(&d) {
                self.stack.push(d);
            }
        }
        self.focus = match ctx.memory(|m| m.focused()) {
            None => Focus::Nowhere,
            Some(_) if ctx.text_edit_focused() => Focus::Text,
            Some(_) => Focus::Other,
        };
    }

    fn save_bookmarks(&mut self) {
        if let Err(e) = store::save_bookmarks(&self.bookmarks) {
            self.error = Some((format!("Could not save bookmarks: {e}"), false));
        }
    }

    /// Save the settings that were changed here. Others may have been changed in another
    /// window: those are taken over.
    fn save_settings(&mut self) {
        let theirs = store::read_settings().unwrap_or_else(|| self.settings_seen.clone());
        let mut all = store::merge_settings(&self.settings, &self.settings_seen, theirs);
        let _ = store::save_settings(&all);
        nav::keep_look(&mut all, &self.settings);
        self.settings = all;
        self.settings_seen = self.settings.clone();
        self.stamps = store::stamps();
    }

    /// Show a message that something finished, long enough to read.
    fn say(&mut self, msg: String) {
        self.status = msg;
        self.said = Some(Instant::now());
    }

    fn new_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    /// The server's files are on screen.
    fn browsing(&self) -> bool {
        self.session.is_some() && self.view == View::Browser
    }

    /// The local pane is in use: commands are for the files on this computer.
    fn on_local(&self) -> bool {
        self.two_sides() && self.local_active
    }

    /// The files on this computer are shown too.
    fn two_sides(&self) -> bool {
        self.settings.local_pane || self.settings.ocean() || self.settings.hall
    }

    fn tell(&mut self, p: Problem) {
        self.error = Some((p.text, p.lost));
    }

    /// Selected items that are currently visible. Items hidden by the search filter or
    /// "show hidden files" are never acted on, even if they were selected before.
    fn selected_entries(&self) -> Arc<Vec<RemoteEntry>> {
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
    fn visible_entries(&self) -> Arc<Vec<RemoteEntry>> {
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

    /// Where downloads go: the folder shown in the local pane, else the download folder.
    fn download_dir(&self) -> PathBuf {
        if self.two_sides() { self.local.dir.clone() } else { self.settings.download_dir.clone() }
    }

    // ------------------------------------------------------------------ connecting

    fn needs_prompt(bm: &Bookmark) -> bool {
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
    fn same_login(&self, bm: &Bookmark) -> Vec<(Uuid, bool)> {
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
    fn connect_to(&mut self, bm: Bookmark, typed_secret: Option<String>) {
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

    fn start_connect(&mut self, bm: Bookmark, typed_secret: Option<String>) {
        if let Err(e) = bm.validate() {
            self.error = Some((e, false));
            return;
        }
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
    fn connect_or_ask(&mut self, bm: Bookmark, login: Login) {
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

    fn connect(&mut self, bm: Bookmark, login: Login, trusted: Option<PublicKey>) {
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
    fn note_login(&mut self, bm: &Bookmark, history: Uuid, login: &Login) {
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
    fn leave_server(&mut self) {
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

    fn close_info(&mut self) {
        if let Some(Calc::Running { cancel, .. }) = self.info_dlg.take().map(|i| i.calc) {
            cancel.store(true, Ordering::Relaxed);
        }
    }

    /// Close a connection that isn't shown anymore, when nothing uses it.
    fn hang_up(&mut self, remote: &SharedRemote) {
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

    fn cancel_connecting(&mut self) {
        if self.connecting.take().is_some() {
            self.conn_gen = self.new_id();
            self.status = "Cancelled".into();
        }
    }

    fn disconnect(&mut self) {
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
    fn add_history(&mut self, bm: &Bookmark) -> Uuid {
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
    fn forget_secrets(&mut self, ids: impl Iterator<Item = Uuid>) {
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
    fn keep_secret(&self, id: Uuid, secret: String) {
        let send = self.send();
        std::thread::spawn(move || {
            if let Err(e) = store::set_secret(id, &secret) {
                send(Event::Tell(e, false));
            }
        });
    }

    // ------------------------------------------------------------------ browsing

    fn list(&mut self, dir: String, select: Vec<String>) {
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

    fn go(&mut self, dir: String) {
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

    fn refresh(&mut self) {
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
    fn close_search(&mut self) {
        if self.session.as_ref().is_some_and(|s| s.search.is_some()) {
            self.end_search();
            // Something may have been changed in the results.
            self.refresh();
        }
    }

    fn end_search(&mut self) {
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
    fn start_search(&mut self, query: String) {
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
    fn calculate_size(&mut self) {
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

    /// Do something on a server, then refresh the list and select what's new.
    fn run_op<F>(&mut self, remote: SharedRemote, select: Vec<String>, f: F)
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

    fn queue_job(&mut self, remote: SharedRemote, job: Job, on_done: Option<Box<dyn FnOnce() + Send>>) {
        let req = self.request(remote, job);
        self.queue.push(&self.rt, Request { on_done, ..req });
        self.transfers_open |= self.settings.open_transfers;
    }

    /// Tells the window that a transfer has finished.
    fn notifier(&self) -> Notify {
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
    fn request(&self, remote: SharedRemote, job: Job) -> Request {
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
            on_done: None,
            notify: self.notifier(),
        }
    }

    fn download(&mut self, entries: Vec<RemoteEntry>, dir: PathBuf) {
        if let Some(r) = self.session.as_ref().map(|s| s.remote.clone()) {
            self.download_from(r, entries, dir);
        }
    }

    fn download_from(&mut self, remote: SharedRemote, entries: Vec<RemoteEntry>, dir: PathBuf) {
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

    fn upload(&mut self, files: Vec<PathBuf>, remote_dir: String) {
        if let Some(r) = self.session.as_ref().map(|s| s.remote.clone()) {
            self.upload_to(r, files, remote_dir);
        }
    }

    fn upload_to(&mut self, remote: SharedRemote, files: Vec<PathBuf>, remote_dir: String) {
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

    fn pick_files(&self, folder: bool, remote_dir: String) {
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

    // ------------------------------------------------------------------ events

    fn event(&mut self, ev: Event) {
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
                }
                let passphrase = matches!(why, Refusal::Passphrase);
                // Asking for a password doesn't help when a key was refused.
                let auto = bm.protocol == Protocol::Sftp && bm.ssh_auth == SshAuth::Auto;
                let with_password = Self::needs_prompt(&bm) || auto || login.secret.is_some() && bm.protocol != Protocol::Sftp;
                let first = auto && login.secret.is_none();
                match why {
                    Refusal::HostKey(issue) => {
                        self.status = "Verify the server's host key".into();
                        self.host_prompt = Some((issue, bm, login));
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
                            self.status = format!("{shown} {}", if shown == 1 { "File" } else { "Files" });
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
                if let Some(t) = self.queue.items.iter().find(|t| t.id == id).cloned() {
                    self.told_transfer(&t);
                    self.note_moved(&t);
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
                    _ => format!("{noun} failed – see Transfers"),
                });
            }
            Event::EditReady { local, path, remote, mtime } => {
                self.status = format!("Editing {} – changes upload automatically when you save", file_name(&path));
                self.edits.push(EditWatch { local, remote_path: path, remote, mtime, upload: None });
            }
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

    /// Something on a server has finished: tell how it went, and show what's there now.
    fn op_ended(&mut self, remote: &SharedRemote, result: Result<String, Problem>) {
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

    // ------------------------------------------------------------------ actions

    fn apply(&mut self, action: Action) {
        match action {
            Action::OpenConnection => {
                let bm = Bookmark { save_secret: false, ..Default::default() };
                self.connect_dlg = Some(ConnectDialog { port: port_text(bm.port), bm, password: String::new(), anonymous: false, more: false, error: None });
            }
            Action::QuickConnect(s) => {
                let s = s.trim().to_string();
                if s.is_empty() {
                    return;
                }
                if let Some(b) = self.bookmarks.iter().find(|b| b.display_name() == s).cloned() {
                    self.connect_to(b, None);
                } else if let Some((b, pw)) = parse_url_secret(&s, None) {
                    let b = Bookmark { save_secret: false, ..b };
                    self.connect_to(b, pw);
                } else {
                    self.error = Some((format!("Cannot understand “{s}”. Use e.g. sftp://user@host or ftp://host"), false));
                }
            }
            Action::Connect(b) => self.connect_to(b, None),
            Action::NewTab => self.new_tab(),
            Action::ShowTab(i) => self.show_tab(i),
            Action::CloseTab(i) => self.close_tab(i),
            Action::TurnTab(on) => {
                let n = self.tabs.len();
                self.show_tab((self.tab + if on { 1 } else { n - 1 }) % n);
            }
            Action::SameInNewTab => {
                if let Some(s) = &self.session {
                    let bm = Bookmark { path: s.cwd.clone(), ..s.bm.clone() };
                    self.connect_to(bm, None);
                }
            }
            Action::CopyFrom(d, dest, cut) => self.copy_from(&d.remote, d.from, d.items.to_vec(), dest, cut),
            Action::Disconnect if self.connecting.is_some() => self.cancel_connecting(),
            Action::Disconnect => self.disconnect(),
            Action::Reconnect => {
                // The same connection gets a new line to the server, so everything that uses
                // it (transfers, folders that are kept up to date) goes on.
                self.error = None;
                if let Some(s) = &self.session {
                    let (remote, dir) = (s.remote.clone(), s.target());
                    self.status = "Reconnecting…".into();
                    self.said = Some(Instant::now());
                    let handle = self.rt.clone();
                    handle.spawn(async move { remote.hang_up().await });
                    self.list(dir, vec![]);
                }
            }
            Action::Refresh => self.refresh(),
            Action::GoTo(d) => self.go(d),
            Action::Back | Action::Forward | Action::Up if self.session.as_ref().is_some_and(|s| s.search.is_some()) => self.close_search(),
            Action::Back | Action::Forward => {
                let back = matches!(action, Action::Back);
                self.filter.clear();
                if let Some(s) = &mut self.session {
                    let from = s.target();
                    if s.nav_undo.is_none() {
                        s.nav_undo = Some((s.back.clone(), s.fwd.clone()));
                    }
                    let (take, put) = if back { (&mut s.back, &mut s.fwd) } else { (&mut s.fwd, &mut s.back) };
                    match take.pop() {
                        Some(d) => {
                            put.push(from);
                            self.list(d, vec![]);
                        }
                        None if s.opening.is_none() => s.nav_undo = None,
                        None => {}
                    }
                }
            }
            Action::Up => {
                self.filter.clear();
                if let Some(s) = &mut self.session {
                    let from = s.target();
                    if from != "/" {
                        s.start_nav();
                        s.back.push(s.cwd.clone());
                        s.fwd.clear();
                        self.list(parent_path(&from), vec![from]);
                    }
                }
            }
            Action::Open(e) => {
                if e.is_dir {
                    self.go(e.path);
                } else {
                    let dir = self.download_dir();
                    self.download(vec![e], dir);
                }
            }
            Action::Download(v) => {
                let dir = self.download_dir();
                self.download(v, dir);
            }
            Action::DownloadInto(v, dir) => self.download(v, dir),
            Action::DownloadTo(v) => {
                let send = self.send();
                let Some(remote) = self.session.as_ref().map(|s| s.remote.clone()) else { return };
                let start = self.download_dir();
                std::thread::spawn(move || {
                    if let Some(d) = rfd::FileDialog::new().set_title("Download To").set_directory(start).pick_folder() {
                        send(Event::PickedDownloadDir(remote, d, v));
                    }
                });
            }
            Action::Upload { folder } => {
                if let Some(s) = &self.session {
                    self.pick_files(folder, s.cwd.clone());
                }
            }
            Action::UploadFiles(files, dir) => self.upload(files, dir),
            Action::NewFolder => {
                // (A bucket can't be called that.)
                let bucket = self.session.as_ref().is_some_and(|s| s.cwd == "/" && matches!(&*s.remote, Remote::Cloud(_)));
                self.ask_name(NameFor::Folder, None, if bucket { String::new() } else { "Untitled Folder".into() })
            }
            Action::NewFile => {
                if let Some((Remote::Cloud(c), "/")) = self.session.as_ref().map(|s| (&*s.remote, s.cwd.as_str())) {
                    self.error = Some((format!("Open a {} first: files can't be created at the top level.", c.bucket_word()), false));
                } else {
                    self.ask_name(NameFor::File, None, "untitled.txt".into());
                }
            }
            Action::DownloadAs(e) => {
                let send = self.send();
                let Some(remote) = self.session.as_ref().map(|s| s.remote.clone()) else { return };
                let start = self.download_dir();
                std::thread::spawn(move || {
                    if let Some(p) = rfd::FileDialog::new().set_title("Download As").set_directory(start).set_file_name(local_name(&e.name)).save_file() {
                        send(Event::PickedDownloadFile(remote, p, e));
                    }
                });
            }
            Action::CopySignedUrl(e, secs) => {
                let Some(s) = &self.session else { return };
                let (remote, send) = (s.remote.clone(), self.send());
                self.rt.spawn(async move {
                    let r = remote.signed_url(&e.path, Duration::from_secs(secs)).await;
                    send(Event::SignedUrl(r.map_err(Into::into)));
                });
            }
            Action::FocusSearch => {
                self.focus_search = true;
                self.local_active = false;
                self.ctx.request_repaint();
            }
            Action::Search => {
                let q = self.filter.trim().to_string();
                if !q.is_empty() {
                    self.start_search(q);
                }
            }
            Action::CloseSearch => self.close_search(),
            Action::ShowInFolder(e) => {
                let dir = parent_path(&e.path);
                self.go(dir.clone());
                self.list(dir, vec![e.path]);
            }
            Action::Synchronize(e) => self.open_sync(e),
            Action::StopWatch(id) => {
                if let Some(i) = self.watches.iter().position(|w| w.id == id) {
                    let w = self.watches.remove(i);
                    w.stop.store(true, Ordering::Relaxed);
                    self.status = format!("No longer keeping {} up to date", w.remote_dir);
                    self.hang_up(&w.remote);
                }
            }
            Action::ToggleLocal => {
                self.settings.local_pane = !self.settings.local_pane;
                self.local_active = false;
                self.save_settings();
                if self.settings.local_pane {
                    self.local_refresh();
                }
            }
            Action::LocalGo(d) => self.local_go(d),
            Action::LocalUp => self.local_up(),
            Action::LocalRefresh => self.local_refresh(),
            Action::LocalOpen(p) => self.open(&p),
            Action::LocalSelectAll => self.local.select_all(self.settings.show_hidden),
            Action::LocalNewFolder => self.local.newfolder = Some("Untitled Folder".into()),
            Action::LocalRename(p) => self.local.ask_rename(p),
            Action::LocalDelete(v) => {
                if self.settings.confirm_delete {
                    self.local.delete = Some(v);
                } else {
                    self.local_trash(v);
                }
            }
            Action::ResumeLeftovers(ids) => self.resume_leftovers(&ids),
            Action::Retry(ids, start_over) => {
                for id in ids {
                    self.retry(id, start_over);
                }
            }
            Action::RemoveTransfers(ids) => {
                for t in self.queue.items.iter().filter(|t| ids.contains(&t.id) && !t.is_active() && t.status() != Status::Done) {
                    let t = t.clone();
                    self.rt.spawn(async move { t.discard().await });
                }
                self.queue.items.retain(|t| t.is_active() || !ids.contains(&t.id));
                self.selected_transfers.retain(|id| !ids.contains(id));
            }
            Action::GotoFolder => {
                self.goto_dlg = self.session.as_ref().map(|s| s.cwd.clone());
            }
            Action::Rename(e) => {
                let n = e.name.clone();
                self.rename_dlg = self.about((e, n));
            }
            Action::Delete(v) => {
                if v.is_empty() {
                    return;
                }
                let Some(a) = self.about(v) else { return };
                if self.settings.ocean() {
                    self.delete_gently(a);
                } else if self.settings.confirm_delete {
                    self.delete_dlg = Some(a);
                } else {
                    self.do_delete(a);
                }
            }
            Action::Terminal(dir) => self.terminal(&dir),
            Action::LocalTerminal(dir) => self.local_terminal(&dir),
            Action::PickEditor => {
                let send = self.send();
                std::thread::spawn(move || {
                    let d = rfd::FileDialog::new().set_title("Choose an Editor");
                    let d = if cfg!(windows) {
                        d.add_filter("Programs", &["exe", "cmd", "bat"])
                    } else if cfg!(target_os = "macos") {
                        d.set_directory("/Applications").add_filter("Applications", &["app"])
                    } else {
                        d.set_directory("/usr/bin")
                    };
                    if let Some(p) = d.pick_file() {
                        send(Event::PickedEditor(p));
                    }
                });
            }
            Action::StopEdit(copy) => {
                if let Some(i) = self.edits.iter().position(|w| w.local == copy) {
                    self.stop_edit(i);
                }
            }
            Action::Info(all) => {
                let Some(e) = all.first().cloned() else { return };
                self.close_info();
                let id = self.new_id();
                let Some(remote) = self.session.as_ref().map(|s| s.remote.clone()) else { return };
                // Of some items the server doesn't tell: suggest something usual.
                // Of files and folders together: what the files have. Folders can be opened anyway.
                let like = all.iter().find(|e| !e.is_dir).unwrap_or(&e);
                let mode = like.permissions.unwrap_or(if like.is_dir { 0o755 } else { 0o644 });
                self.info_dlg = Some(InfoDialog { id, remote, entry: e, all, inside: Inside::No, mode, octal: format!("{mode:03o}"), applying: false, tab: InfoTab::General, calc: Calc::No });
            }
            Action::Edit(e) => self.edit(e),
            Action::CopyUrl(e) => {
                if let Some(s) = &self.session {
                    self.ctx.copy_text(entry_url(&s.bm, &e.path));
                    self.status = "URL copied to clipboard".into();
                }
            }
            Action::NewBookmark => {
                if self.session.is_none() {
                    self.bm_editor = Some(BookmarkEditor::new(Bookmark::default(), String::new(), true));
                }
                // While connected: a bookmark of this server and folder.
                if let Some(s) = &self.session {
                    let mut bm = s.bm.clone();
                    bm.id = Uuid::new_v4();
                    bm.path = s.cwd.clone();
                    let pw = self.session_secrets.get(&s.bm.id).cloned().unwrap_or_default();
                    self.bm_editor = Some(BookmarkEditor::new(bm, pw, true));
                }
            }
            Action::EditBookmark(id) => {
                if let Some(bm) = self.bookmarks.iter().find(|b| b.id == id).cloned() {
                    let looking = bm.save_secret;
                    let known = self.session_secrets.get(&id).filter(|_| !looking).cloned().unwrap_or_default();
                    self.bm_editor = Some(BookmarkEditor { looking, ..BookmarkEditor::new(bm, known, false) });
                    if looking {
                        let send = self.send();
                        std::thread::spawn(move || send(Event::EditorSecret { id, secret: store::get_secret(id).unwrap_or_default() }));
                    }
                }
            }
            Action::DuplicateBookmark(id) => {
                if let Some(mut bm) = self.bookmarks.iter().find(|b| b.id == id).cloned() {
                    let old = bm.id;
                    bm.id = Uuid::new_v4();
                    bm.name = format!("{} (copy)", bm.display_name());
                    let new = bm.id;
                    std::thread::spawn(move || {
                        if let Some(s) = store::get_secret(old) {
                            let _ = store::set_secret(new, &s);
                        }
                    });
                    let i = self.bookmarks.iter().position(|b| b.id == old).map(|i| i + 1).unwrap_or(self.bookmarks.len());
                    self.selected_bookmark = Some(bm.id);
                    self.bookmarks.insert(i, bm);
                    self.save_bookmarks();
                }
            }
            Action::DeleteBookmark(id) => self.bookmark_delete = self.bookmarks.iter().find(|b| b.id == id).cloned(),
            Action::Import => self.open_import(),
            Action::ClearHistory => {
                let ids: Vec<Uuid> = self.history.drain(..).map(|h| h.id).collect();
                self.forget_secrets(ids.into_iter());
                let _ = store::save_history(&self.history);
                crate::moved::clear();
                self.hall.moved.clear();
            }
            Action::SetView(v) => {
                self.view = if self.view == v && v != View::Browser && self.session.is_some() { View::Browser } else { v };
                self.local_active = false;
            }
            Action::ShowTransfers => self.transfers_open = !self.transfers_open,
            Action::Preferences => self.prefs_open = true,
            Action::About => self.about_open = true,
            Action::Update => self.update_asked(),
            Action::Changelog => self.show_changelog(self.newer_version()),
            Action::Cut(items) => self.clip(items, true),
            Action::Copy(items) => self.clip(items, false),
            Action::Paste(dest) => self.paste(dest),
            Action::CopyInto(items, dest) => self.copy_items(items, dest),
            Action::Duplicate(items) => match &items[..] {
                [] => {}
                [one] => {
                    // Search results can be from any folder.
                    let known = |s: &Session| s.entries.iter().chain(s.search.iter().flat_map(|f| &f.found)).map(|e| e.path.clone()).collect();
                    let known: HashSet<String> = self.session.as_ref().map(known).unwrap_or_default();
                    let parent = parent_path(&one.path);
                    let there = |n: &str| known.contains(&join_path(&parent, n));
                    let name = if one.is_dir { unique_dir_name(&one.name, there) } else { unique_name(&one.name, there) };
                    self.ask_name(NameFor::Duplicate(one.clone()), Some(parent), name);
                }
                _ => {
                    let mut by_folder: std::collections::BTreeMap<String, Vec<RemoteEntry>> = Default::default();
                    for e in items {
                        by_folder.entry(parent_path(&e.path)).or_default().push(e);
                    }
                    for (dest, items) in by_folder {
                        self.copy_items(items, dest);
                    }
                }
            },
            Action::LocalCopy(files) => self.clip_local(files),
            Action::LocalPaste => self.paste_local(),
            Action::LocalMove(files, to) => self.local_move(files, to),
            Action::SetTheme(t) => self.set_theme(t),
            Action::SetHall(on) => self.set_hall(on),
            Action::HallDetail(d) => self.set_hall_detail(d),
            Action::HallMeasure => {
                (self.settings.hall_detail, self.settings.hall_chosen) = (None, false);
                self.save_settings();
            }
            Action::LessMotion(on) => self.set_less_motion(on),
            Action::LocalPick => {
                let (send, start) = (self.send(), self.local.dir.clone());
                std::thread::spawn(move || {
                    if let Some(d) = rfd::FileDialog::new().set_directory(start).pick_folder() {
                        send(Event::PickedLocal(d));
                    }
                });
            }
            Action::ToggleHidden => {
                self.settings.show_hidden = !self.settings.show_hidden;
                self.save_settings();
            }
            Action::NewBrowser => self.new_window(None),
            Action::Move(items, dest, from_clip) => {
                let Some(s) = &self.session else { return };
                let remote = s.remote.clone();
                // One move at a time: two moves into the same folder could otherwise both
                // pass the name check and overwrite each other on FTP / cloud storage.
                if self.moving.as_ref().is_some_and(|m| Arc::ptr_eq(m, &remote)) {
                    self.status = "Another move is still running; try again when it's done.".into();
                    return;
                }
                let send = self.send();
                self.moving = Some(remote.clone());
                self.status = format!("Moving {} item(s) to {dest}…", items.len());
                self.rt.spawn(async move {
                    let res = async { remote.fresh(true).await?.move_items(&items, &dest).await }.await;
                    let (result, moved) = match res {
                        Err(e) => (Err(e.into()), HashSet::new()),
                        Ok((moved, skipped)) if skipped.is_empty() => (Ok(format!("Moved {moved} item(s) to {dest}")), items.iter().map(|e| e.path.clone()).collect()),
                        Ok((moved, skipped)) => {
                            let list: Vec<String> = skipped.iter().map(|(e, why)| format!("• {}: {why}", e.name)).collect();
                            let head = if moved == 0 { "Nothing was moved:".to_string() } else { format!("Moved {moved} item(s) to {dest}, but not:") };
                            let not: HashSet<&String> = skipped.iter().map(|(e, _)| &e.path).collect();
                            let done = items.iter().map(|e| &e.path).filter(|p| !not.contains(p)).cloned().collect();
                            (Err(Problem { text: format!("{head}\n{}", list.join("\n")), lost: false }), done)
                        }
                    };
                    send(Event::MoveDone { remote, result, moved, dest, from_clip });
                });
            }
            Action::SelectAll => {
                let all: HashSet<String> = self.visible_entries().iter().map(|e| e.path.clone()).collect();
                if let Some(s) = &mut self.session {
                    s.selected = Arc::new(all);
                }
            }
            Action::Quit => self.ctx.send_viewport_cmd(egui::ViewportCommand::Close), // asks first if transfers run
        }
    }

    /// The layout with menu bar, toolbar and lists.
    fn classic_ui(&mut self, ui: &mut egui::Ui, acts: &mut Vec<Action>) {
        let ctx = ui.ctx().clone();
        egui::Panel::top("menubar").frame(egui::Frame::new().fill(bg()).inner_margin(egui::Margin::symmetric(4, 2))).show(ui, |ui| {
            self.menu_bar(ui, acts);
        });
        egui::Panel::top("toolbar")
            .frame(egui::Frame::new().fill(toolbar_bg()).inner_margin(egui::Margin::symmetric(6, 4)).stroke(Stroke::new(1.0, border())))
            .show(ui, |ui| {
                self.toolbar(ui, acts);
            });
        if self.tabs.len() > 1 {
            let f = egui::Frame::new().fill(toolbar_bg()).inner_margin(egui::Margin { left: 6, right: 6, top: 3, bottom: 0 });
            egui::Panel::top("tabs").frame(f).show(ui, |ui| self.tab_bar(ui, acts));
        }
        let two = self.settings.local_pane;
        let bar = egui::Frame::new().fill(bg()).inner_margin(egui::Margin::symmetric(6, 4));
        if !two {
            egui::Panel::top("pathbar").frame(bar).show(ui, |ui| self.path_bar(ui, acts));
        }
        egui::Panel::bottom("statusbar")
            .frame(egui::Frame::new().fill(toolbar_bg()).inner_margin(egui::Margin::symmetric(8, 3)).stroke(Stroke::new(1.0, border())))
            .show(ui, |ui| {
                self.status_bar(ui);
            });
        if two {
            let w = ui.available_width();
            let r = egui::Panel::left("local_files")
                .resizable(true)
                .default_size(w * 0.42)
                .size_range(220.0..=(w - 330.0).max(221.0))
                .frame(egui::Frame::new().fill(bg()))
                .show(ui, |ui| self.local_pane(ui, acts));
            self.local.rect = r.response.rect;
        } else {
            self.local.rect = egui::Rect::NOTHING;
        }
        egui::CentralPanel::default().frame(egui::Frame::new().fill(bg())).show(ui, |ui| {
            if two {
                egui::Panel::top("pathbar2").frame(bar).show(ui, |ui| self.path_bar(ui, acts));
            }
            match self.view {
                View::Bookmarks => self.bookmark_list(ui, acts, false),
                View::History => self.bookmark_list(ui, acts, true),
                View::Browser => self.browser(ui, acts),
            }
            self.drop_hint(ui);
        });

        self.internal_drag(&ctx, acts);
        self.local_drag(&ctx, acts);
    }

    /// A question about something on the server that's shown now.
    fn about<T>(&self, what: T) -> Option<About<T>> {
        self.session.as_ref().map(|s| About { remote: s.remote.clone(), what })
    }

    /// Ask for the name of something new, in the current folder or another one.
    fn ask_name(&mut self, what: NameFor, folder: Option<String>, name: String) {
        let Some(dir) = folder.or_else(|| self.session.as_ref().map(|s| s.cwd.clone())) else { return };
        self.create_dlg = self.about((what, dir, name));
    }

    fn do_delete(&mut self, a: About<Vec<RemoteEntry>>) {
        let About { remote, what: v } = a;
        let n = v.len();
        self.status = format!("Deleting {n} item(s)…");
        self.run_op(remote, vec![], move |r| {
            Box::pin(async move { future::delete_all(&r, &v).await })
        });
    }

}

impl CyberTuxApp {
    /// Stop everything so the process can't outlive the main window.
    fn shutdown(&mut self) {
        dbg_log("shutdown: start");
        self.note_unfinished(true);
        self.queue.items.iter().for_each(|t| t.stop());
        // The window closes right away; main() then gives the stopped transfers a moment
        // to delete their partial files before the process exits.
        self.transfers_open = false;
        self.delete_copies();
        for w in self.watches.drain(..) {
            w.stop.store(true, Ordering::Relaxed);
        }
        self.end_search();
        self.close_info();
        self.session = None;
        // Safety net: if the window system doesn't let the event loop finish, end anyway.
        std::thread::spawn(|| {
            std::thread::sleep(Duration::from_secs(6));
            crate::resume::leave();
            crate::update::start_next();
            std::process::exit(0);
        });
    }

    /// Closing the main window (X button, Alt+F4, taskbar, File > Exit) quits the whole app:
    /// the Transfers window goes with it and running transfers are stopped. Ask first if
    /// something would be lost by that.
    fn closing(&mut self, ctx: &egui::Context) {
        if !ctx.input(|i| i.viewport().close_requested()) {
            return;
        }
        // Something may have been saved in an editor just now.
        self.poll_edits(true);
        dbg_log(&format!("close requested (quitting={}, active={})", self.quitting, self.queue.active_count()));
        if self.quitting || self.can_quit() {
            self.shutdown();
            return;
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        self.quit_confirm = true;
        // The question can't be seen while the window is minimized.
        if ctx.input(|i| i.viewport().minimized) == Some(true) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        }
        ctx.request_repaint();
    }

    /// From the menu at the top of the screen, the Dock, or a link in another program.
    #[cfg(target_os = "macos")]
    fn from_macos(&mut self, ctx: &egui::Context) {
        use crate::mac::Wish;
        for w in crate::mac::wishes() {
            let act = match w {
                Wish::Quit => {
                    ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Close); // asks first if transfers run
                    continue;
                }
                Wish::About => Action::About,
                Wish::Preferences => Action::Preferences,
                Wish::Update => Action::Update,
                Wish::NewWindow => Action::NewBrowser,
                // In this window if nothing is going on in it.
                Wish::Open(address) if self.session.is_some() || self.connecting.is_some() || !self.pending_actions.is_empty() || self.modal_open() => {
                    self.new_window(Some(address));
                    continue;
                }
                Wish::Open(address) => Action::QuickConnect(address),
            };
            self.pending_actions.push(act);
            // These open in the main window.
            ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Focus);
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        }
    }

    fn keyboard(&mut self, ctx: &egui::Context, acts: &mut Vec<Action>) {
        let paste = ctx.input(|i| self.keys.paste(i));
        if self.modal_open() {
            return;
        }
        // These work everywhere, also while typing in a text field.
        const ALT: egui::Modifiers = egui::Modifiers::ALT;
        let bookmark = self.current_bookmark();
        ctx.input(|i| {
            if pressed(i, CTRL, Key::N) {
                acts.push(Action::NewBrowser);
            }
            if pressed(i, CTRL, Key::O) {
                acts.push(Action::OpenConnection);
            }
            if pressed(i, CTRL, Key::B) {
                acts.push(Action::SetView(View::Bookmarks));
            }
            if pressed(i, CTRL_SHIFT, Key::B) {
                acts.push(Action::NewBookmark);
            }
            if let (Some(id), true) = (bookmark, pressed(i, CTRL, Key::E)) {
                acts.push(Action::EditBookmark(id));
            }
            if pressed(i, CTRL, Key::F) {
                acts.push(Action::FocusSearch);
            }
            if pressed(i, CTRL_SHIFT, Key::T) {
                acts.push(Action::NewTab);
            }
            if pressed(i, CTRL, Key::W) && (self.tabs.len() > 1 || self.session.is_some()) {
                acts.push(Action::CloseTab(self.tab));
            }
            if self.tabs.len() > 1 {
                if pressed(i, CTRL, Key::PageDown) || pressed(i, egui::Modifiers::CTRL, Key::Tab) {
                    acts.push(Action::TurnTab(true));
                }
                if pressed(i, CTRL, Key::PageUp) || pressed(i, egui::Modifiers::CTRL | egui::Modifiers::SHIFT, Key::Tab) {
                    acts.push(Action::TurnTab(false));
                }
            }
            if pressed(i, CTRL, Key::T) {
                acts.push(Action::ShowTransfers);
            }
            if pressed(i, CTRL, Key::Comma) {
                acts.push(Action::Preferences);
            }
        });
        // What's pressed now is meant for the field or button that has the focus, or for the
        // menu that's open. (Esc has already taken the focus away by now.)
        let menu = egui::Popup::is_any_open(ctx);
        if self.focus != Focus::Nowhere || ctx.egui_wants_keyboard_input() || menu {
            return;
        }
        ctx.input(|i| {
            if hidden_key(i) {
                acts.push(Action::ToggleHidden);
            }
            if pressed(i, CTRL, Key::Y) && (self.session.is_some() || self.connecting.is_some()) {
                acts.push(Action::Disconnect);
            }
        });
        if self.on_local() {
            self.local_keyboard(ctx, acts, paste);
            return;
        }
        if self.view == View::Bookmarks {
            self.move_in_bookmarks(ctx, acts);
        }
        if !self.browsing() {
            return;
        }
        self.move_in_list(ctx);
        let mac = cfg!(target_os = "macos");
        let sel = self.selected_entries();
        // Esc closes windows and drags first; only then does it cancel a pending cut.
        let esc_busy = self.drag_items.is_some() || !self.windows_open().is_empty();
        let searching = self.session.as_ref().is_some_and(|s| s.search.is_some());
        ctx.input(|i| {
            if pressed(i, CTRL, Key::G) {
                acts.push(Action::GotoFolder);
            }
            if pressed(i, CTRL_SHIFT, Key::F) {
                acts.push(Action::NewFile);
            }
            if pressed(i, CTRL_SHIFT, Key::N) {
                acts.push(Action::NewFolder);
            }
            if key(i, Key::Escape) && searching && !esc_busy {
                acts.push(Action::CloseSearch);
            }
            if key(i, Key::F5) || pressed(i, CTRL, Key::R) {
                acts.push(Action::Refresh);
            }
            if up_key(i) || pressed(i, CTRL, Key::ArrowUp) {
                acts.push(Action::Up);
            }
            if pressed(i, ALT, Key::ArrowLeft) || mac && pressed(i, CTRL, Key::OpenBracket) {
                acts.push(Action::Back);
            }
            if pressed(i, ALT, Key::ArrowRight) || mac && pressed(i, CTRL, Key::CloseBracket) {
                acts.push(Action::Forward);
            }
            if pressed(i, ALT, Key::ArrowUp) {
                acts.push(Action::Upload { folder: false });
            }
            if pressed(i, CTRL, Key::A) {
                acts.push(Action::SelectAll);
            }
            if paste {
                if let Some(s) = &self.session {
                    acts.push(Action::Paste(s.cwd.clone()));
                }
            }
            let cut_waiting = matches!(self.clipboard, Some(Clip::Remote { cut: true, .. }));
            if key(i, Key::Escape) && cut_waiting && !esc_busy && !searching {
                acts.push(Action::Cut(Vec::new())); // cancel a pending cut
            }
            if sel.is_empty() {
                return;
            }
            if delete_key(i) {
                acts.push(Action::Delete(sel.to_vec()));
            }
            if pressed(i, ALT, Key::ArrowDown) {
                acts.push(Action::Download(sel.to_vec()));
            }
            if pressed(i, CTRL, Key::D) {
                acts.push(Action::Duplicate(sel.to_vec()));
            }
            // Ctrl+X and Ctrl+C arrive as Cut and Copy events, not as key presses.
            if i.events.iter().any(|e| matches!(e, egui::Event::Cut)) {
                acts.push(Action::Cut(sel.to_vec()));
            }
            if i.events.iter().any(|e| matches!(e, egui::Event::Copy)) {
                acts.push(Action::Copy(sel.to_vec()));
            }
            if !sel.is_empty() && (pressed(i, ALT, Key::Enter) || pressed(i, CTRL, Key::I)) {
                acts.push(Action::Info(sel.to_vec()));
            }
            if let [one] = &sel[..] {
                if key(i, Key::Enter) || (one.is_dir && pressed(i, CTRL, Key::ArrowDown)) {
                    acts.push(Action::Open(one.clone()));
                }
                if key(i, Key::F2) {
                    acts.push(Action::Rename(one.clone()));
                }
            }
        });
    }

    /// Files and folders dragged in from the desktop (Nemo, Dolphin, …): upload into the
    /// folder row under the pointer, or into the current folder.
    fn desktop_drops(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        let own = |p: &std::path::Path| p.starts_with(out::dragged_dir());
        let hovering = ctx.input(|i| i.raw.hovered_files.iter().any(|f| !f.path.as_deref().is_some_and(own)));
        let dropped = ctx.input(|i| i.raw.dropped_files.clone());
        if !hovering && dropped.is_empty() {
            self.drop_at = None;
            return;
        }
        if hovering || self.drop_at.is_none() {
            self.drop_at = Some(self.drop_place(ctx, frame));
        }
        if hovering {
            // The pointer doesn't send events during a drag: keep polling it.
            ctx.request_repaint_after(Duration::from_millis(40));
        }
        if dropped.is_empty() {
            return;
        }
        // Where the pointer was last during the drag: it can have moved on since.
        let files: Vec<PathBuf> = dropped.into_iter().map(|f| f.path().to_path_buf()).filter(|p| !p.as_os_str().is_empty()).collect();
        // Taken out of this window, and back in.
        if files.iter().any(|f| own(f)) {
            self.drop_at = None;
            self.say("To move things inside CyberTux, keep the pointer in the window".into());
            return;
        }
        match self.drop_at.take() {
            Some(DropAt::Remote(dir)) if !files.is_empty() => {
                self.status = format!("Uploading {} to {dir}", plural(files.len(), "item"));
                self.upload(files, dir);
            }
            Some(DropAt::Local) => self.say("Drop files on the server's side to upload them".into()),
            Some(DropAt::Nowhere) => self.say("Open a folder on a server first, to upload files into it".into()),
            _ => {}
        }
    }

    fn drop_place(&self, ctx: &egui::Context, frame: &eframe::Frame) -> DropAt {
        // The dialogs in front are about something else.
        if !self.browsing() || self.modal_open() {
            return DropAt::Nowhere;
        }
        let ppp = ctx.pixels_per_point();
        let pos = crate::dnd::pointer_pos(frame).map(|(x, y)| egui::pos2(x / ppp, y / ppp));
        if pos.is_some_and(|p| self.two_sides() && self.local.rect.contains(p)) {
            return DropAt::Local;
        }
        let folder = pos.and_then(|p| self.drop_targets.iter().find(|(r, _)| r.contains(p)).map(|(_, d)| d.clone()));
        match folder.or_else(|| self.session.as_ref().map(|s| s.cwd.clone())) {
            Some(d) => DropAt::Remote(d),
            None => DropAt::Nowhere,
        }
    }

    /// Show where dragged files would go.
    fn drop_hint(&self, ui: &egui::Ui) {
        let Some(DropAt::Remote(dir)) = &self.drop_at else { return };
        let r = ui.max_rect();
        ui.painter().rect_stroke(r.shrink(2.0), CornerRadius::same(4), Stroke::new(2.0, accent()), egui::StrokeKind::Inside);
        let here = self.session.as_ref().is_some_and(|s| s.cwd == *dir);
        let text = if here { format!("Drop to upload to {dir}") } else { format!("Drop to upload into “{}”", file_name(dir)) };
        let galley = ui.painter().layout_no_wrap(text, egui::FontId::proportional(14.0), Color32::WHITE);
        let pill = egui::Rect::from_center_size(egui::pos2(r.center().x, r.max.y - 28.0), galley.size() + Vec2::new(28.0, 14.0));
        ui.painter().rect_filled(pill, CornerRadius::same(14), accent());
        ui.painter().galley(pill.center() - galley.size() / 2.0, galley, Color32::WHITE);
    }
}

/// On a Mac, a click with the Control key held is a right click.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn control_click(events: &mut [egui::Event], held: &mut bool) {
    for e in events {
        let egui::Event::PointerButton { button: button @ egui::PointerButton::Primary, pressed, modifiers, .. } = e else { continue };
        if *pressed {
            *held = modifiers.ctrl && !modifiers.mac_cmd;
        }
        if *held {
            *button = egui::PointerButton::Secondary;
            *held = *pressed;
        }
    }
}

impl eframe::App for CyberTuxApp {
    /// Also called while the window is minimized or covered, when `ui` isn't.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        #[cfg(target_os = "macos")]
        self.from_macos(ctx);
        self.handle_events();
        self.poll_edits(false);
        self.note_unfinished(false);
        self.closing(ctx);
        #[cfg(target_os = "macos")]
        crate::mac::busy(if self.queue.active_count() > 0 {
            crate::mac::Busy::Transferring
        } else if !self.edits.is_empty() || !self.watches.is_empty() {
            crate::mac::Busy::Watching
        } else {
            crate::mac::Busy::No
        });
        if !self.edits.is_empty() || !self.watches.is_empty() || self.queue.active_count() > 0 {
            ctx.request_repaint_after(Duration::from_secs(1));
        }
    }

    /// A quick tap on a touchpad can press and release the button within one frame. Lists
    /// then open behind the dialog they belong to, so let the release wait for the next frame.
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        let id = raw.viewport_id;
        if let Some(mut waiting) = self.later.remove(&id) {
            waiting.append(&mut raw.events);
            raw.events = waiting;
        }
        #[cfg(target_os = "macos")]
        control_click(&mut raw.events, &mut self.control_held);
        // Tab goes to the other shore, not from button to button.
        if self.settings.ocean() && id == ViewportId::ROOT && self.focus == Focus::Nowhere && !self.modal_open() && !egui::Popup::is_any_open(ctx) {
            let tab = |e: &egui::Event| matches!(e, egui::Event::Key { key: Key::Tab, modifiers, .. } if !modifiers.command && !modifiers.alt);
            self.future.tab_key |= raw.events.iter().any(|e| tab(e) && matches!(e, egui::Event::Key { pressed: true, .. }));
            raw.events.retain(|e| !tab(e));
        }
        let mut down: Vec<egui::PointerButton> = Vec::new();
        let split = raw.events.iter().position(|e| match e {
            egui::Event::PointerButton { button, pressed: true, .. } => {
                down.push(*button);
                false
            }
            egui::Event::PointerButton { button, pressed: false, .. } => down.contains(button),
            _ => false,
        });
        if let Some(i) = split {
            self.later.insert(id, raw.events.split_off(i));
            ctx.request_repaint_of(id);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = &ui.ctx().clone();
        // Light/dark can change with the system theme: pick this frame's palette.
        icons::pal::set_dark(ctx.theme() == egui::Theme::Dark);
        let focused = ctx.input(|i| i.focused);
        if focused && !self.focused {
            self.reload_shared();
        }
        self.focused = focused;
        self.note_text_size(ctx);
        self.note_title();
        let mut acts: Vec<Action> = std::mem::take(&mut self.pending_actions);
        // Keys first, for what was on screen when they were pressed: an Enter that closes a
        // dialog or leaves a text field must not also open the selected file.
        self.take_keys(ctx);
        if self.settings.ocean() {
            self.note_picked(ctx);
            self.desktop_drops(ctx, frame);
            egui::CentralPanel::default().frame(egui::Frame::NONE).show(ui, |ui| {
                self.future_ui(ui, &mut acts);
                self.drop_hint(ui);
            });
        } else {
            self.keyboard(ctx, &mut acts);
            self.note_picked(ctx);
            self.desktop_drops(ctx, frame);
            if !self.settings.hall {
                self.hall_left(frame);
            }
            if self.settings.hall {
                self.warehouse_ui(ui, frame, &mut acts);
            } else {
                self.classic_ui(ui, &mut acts);
            }
        }
        self.drag_outside(ctx, frame);
        self.dialogs(ctx, &mut acts);
        self.transfers_window(ctx);
        self.local_poll();

        for a in acts {
            self.apply(a);
        }
        self.note_front(ctx);
        if self.connecting.is_some() || self.queue.active_count() > 0 || !self.watches.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
    }
}

/// Timestamped debug output, enabled with CYBERTUX_DEBUG=1.
pub fn dbg_log(msg: &str) {
    if std::env::var_os("CYBERTUX_DEBUG").is_some() {
        eprintln!("[{}] {msg}", chrono::Local::now().format("%H:%M:%S%.3f"));
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn control_click_is_a_right_click() {
        use egui::PointerButton::{Primary, Secondary};
        let click = |pressed, ctrl, mac_cmd| egui::Event::PointerButton {
            pos: egui::Pos2::ZERO,
            button: Primary,
            pressed,
            modifiers: egui::Modifiers { ctrl, mac_cmd, command: mac_cmd, ..Default::default() },
        };
        let mut held = false;
        let mut buttons = |mut e: Vec<egui::Event>| {
            control_click(&mut e, &mut held);
            e.iter().map(|e| if let egui::Event::PointerButton { button, .. } = e { *button } else { unreachable!() }).collect::<Vec<_>>()
        };
        assert_eq!(buttons(vec![click(true, false, false), click(false, true, false)]), [Primary, Primary]);
        // The key can be let go before the button.
        assert_eq!(buttons(vec![click(true, true, false)]), [Secondary]);
        assert_eq!(buttons(vec![click(false, false, false), click(true, false, false)]), [Secondary, Primary]);
        assert_eq!(buttons(vec![click(false, false, false), click(true, true, true)]), [Primary, Primary]);
    }
}
