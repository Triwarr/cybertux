//! The CyberTux user interface, laid out like the Windows Cyberduck client:
//! menu bar, big-icon toolbar, path bar with Bookmarks/History toggles and
//! search, the file browser, a status bar and a separate Transfers window.

mod actions;
mod browser;
mod cert_ui;
mod changelog_ui;
mod connect;
mod dialogs;
mod edit;
mod edit_conflict;
mod edit_saved;
mod events;
mod exists_ui;
mod future;
mod import_ui;
mod input;
mod listing;
mod local_pane;
mod menus;
mod nav;
mod out;
mod queue_ui;
mod quick;
mod schedule_ui;
mod sync_ui;
mod tabs;
mod terminal;
mod transfer;
mod unfinished_ui;
mod update_ui;
#[cfg_attr(not(feature = "datacenter"), path = "app/no_warehouse.rs")]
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
    Certificate(crate::cert::CertIssue),
    /// A password for something else than the server itself.
    Extra(crate::ssh::NeedsPassword),
    Other,
}

impl Refusal {
    fn of(e: &anyhow::Error) -> Refusal {
        match e.downcast_ref::<HostKeyIssue>() {
            Some(i) => Refusal::HostKey(i.clone()),
            None if crate::cert::issue_of(e).is_some() => Refusal::Certificate(crate::cert::issue_of(e).unwrap()),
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
    FetchEdit(edit::Fetch),
    EditReady(edit::Fetch, Option<SystemTime>),
    /// The user's version is uploaded with another name.
    EditRenamed { local: PathBuf, path: String },
    ScheduleLooked { id: Uuid, look: bool, result: Result<Box<schedule_ui::Found>, String> },
    /// Quick View: what's in the file.
    Looked { id: u64, date: Option<SystemTime>, seen: quick::Seen },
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
    Cert,
    Create,
    Goto,
    Rename,
    DeleteBookmark,
    Delete,
    LocalName,
    LocalDelete,
    Vanished,
    Exists,
    Kept,
    Conflict,
    ViewerSave,
    Quit,
    Error,
    // Windows, which can be behind each other.
    Viewer,
    Schedules,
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
    QuickView(RemoteEntry),
    Schedules,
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
    LocalQuickView(PathBuf),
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
    cert_prompt: Option<cert_ui::CertPrompt>,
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
    kept: edit_saved::KeptFiles,
    viewers: Vec<quick::Viewer>,
    schedules: schedule_ui::Schedules,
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
            cert_prompt: None,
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
            kept: Default::default(),
            viewers: Vec::new(),
            schedules: Default::default(),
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
        app.find_kept();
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
            (self.cert_prompt.is_some(), Dlg::Cert),
            (self.create_dlg.is_some(), Dlg::Create),
            (self.goto_dlg.is_some(), Dlg::Goto),
            (self.rename_dlg.is_some(), Dlg::Rename),
            (self.bookmark_delete.is_some(), Dlg::DeleteBookmark),
            (self.delete_dlg.is_some(), Dlg::Delete),
            (self.local.naming(), Dlg::LocalName),
            (self.local.delete.is_some(), Dlg::LocalDelete),
            (self.vanished().is_some(), Dlg::Vanished),
            (!self.questions.is_empty(), Dlg::Exists),
            (self.kept.open, Dlg::Kept),
            (self.conflict_open(), Dlg::Conflict),
            (self.viewer_asks(), Dlg::ViewerSave),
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
            (!self.viewers.is_empty(), Dlg::Viewer),
            (self.schedules.open, Dlg::Schedules),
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
            (_, Dlg::Viewer) => self.viewer_window().unwrap_or(window_id(d)),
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
                let active = !self.on_local();
                let (name, about) = match &self.session {
                    Some(s) => (s.bm.display_name(), s.bm.protocol.short().to_string()),
                    None => ("Remote".to_string(), "Not connected".to_string()),
                };
                pane_title(ui, Icon::Globe, &name, &about, active);
                if let Some(s) = self.session.as_ref().filter(|s| self.view == View::Browser && !s.loading) {
                    let sel = s.selected.clone();
                    let says = counted(self.visible_entries().iter().map(|e| (e.is_dir, e.size.filter(|_| !e.is_dir).unwrap_or(0), sel.contains(&e.path))));
                    pane_count(ui, &says);
                }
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
        self.poll_schedules();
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
        } else if self.has_schedules() {
            ctx.request_repaint_after(Duration::from_secs(20));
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
/// Where copies are of files that are being looked at or edited.
pub fn edit_copies() -> PathBuf {
    edit::copies_dir()
}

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
