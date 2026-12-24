//! Opening files with other programs, and editing files from the server: a copy is opened in
//! an editor, and uploaded again whenever it's saved.

use super::*;
use crate::remote::Version;
use crate::upload::Base;
use std::path::Path;

/// A file from the server that's open in an editor.
pub(super) struct EditWatch {
    pub local: PathBuf,
    pub remote_path: String,
    pub remote: SharedRemote,
    /// The date of the version that was uploaded last (or downloaded).
    pub mtime: Option<SystemTime>,
    /// The last upload.
    pub upload: Option<Arc<Transfer>>,
    /// The version on the server that the copy was made from. Only that one is replaced.
    pub base: Arc<Base>,
    /// Somebody else changed it there: the user has to choose.
    pub conflict: Option<edit_conflict::Conflict>,
    /// It's open in CyberTux's own viewer. When that's closed, it's over.
    pub quick: bool,
}

impl EditWatch {
    /// The copy on this computer has changes that aren't on the server.
    pub fn pending(&self) -> bool {
        self.conflict.is_some() || self.upload.as_ref().is_some_and(|t| t.status() != Status::Done)
    }
}

/// What happens with a file from the server when it's here.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum For {
    /// Open it in an editor.
    Edit,
    /// Show it in CyberTux.
    Look,
    /// Replace the copy that's being edited.
    Reload,
    /// Put it next to that copy.
    Compare,
}

/// A file from the server, on its way or here.
pub(super) struct Fetch {
    pub remote: SharedRemote,
    pub entry: RemoteEntry,
    pub local: PathBuf,
    /// The version it is.
    pub base: Version,
    pub to: For,
}

/// Copies left by a program that crashed are kept this long: they can have changes that
/// never reached the server.
const KEEP_DAYS: u64 = 14;

/// Where the copies are while they're being edited.
pub(super) fn copies_dir() -> PathBuf {
    store::cache_dir().join("edit")
}

/// A folder for one copy, which others on this computer can't look into.
fn new_copy_dir() -> std::io::Result<PathBuf> {
    let all = copies_dir();
    std::fs::create_dir_all(&all)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&all, std::fs::Permissions::from_mode(0o700))?;
    }
    let dir = all.join(Uuid::new_v4().to_string());
    std::fs::create_dir(&dir)?;
    Ok(dir)
}

/// Delete copies from long ago.
pub(super) fn clean_old_copies() {
    let age = |p: &Path| p.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).unwrap_or_default();
    let all = [copies_dir(), crate::copy::copies_dir(), super::future::kept_dir(), super::out::dragged_dir()];
    for dir in all.iter().flat_map(std::fs::read_dir).flatten().flatten().map(|e| e.path()) {
        let files = std::fs::read_dir(&dir).into_iter().flatten().flatten().map(|e| e.path());
        // A note goes together with the folder it's about.
        let youngest = files.chain([dir.clone(), dir.with_extension("")]).filter(|p| p.exists()).map(|p| age(&p)).min().unwrap_or_default();
        if youngest > Duration::from_secs(KEEP_DAYS * 86_400) {
            let _ = std::fs::remove_dir_all(&dir).or_else(|_| std::fs::remove_file(&dir));
        }
    }
}

impl CyberTuxApp {
    /// Download a file to a temporary place and open it in an editor.
    pub(super) fn edit(&mut self, e: RemoteEntry) {
        let Some(remote) = self.session.as_ref().map(|s| s.remote.clone()) else { return };
        // It's open already: a second copy would only overwrite the first one's changes.
        self.poll_edits(true);
        if let Some(i) = self.edits.iter().position(|w| w.remote_path == e.path && Arc::ptr_eq(&w.remote, &remote) && w.local.is_file()) {
            let w = &mut self.edits[i];
            let same = std::fs::metadata(&w.local).ok().map(|m| m.len()) == e.size;
            if same || w.pending() {
                w.quick = false;
                let (p, editor, send) = (w.local.clone(), self.settings.editor.clone(), self.send());
                std::thread::spawn(move || edit_file(&p, &editor).map_err(|e| send(Event::Tell(e, true))));
                self.status = format!("{} is open already", e.name);
                return;
            }
            // Somebody else changed it on the server: get that one.
            self.forget_edit(i);
        }
        self.status = format!("Opening {}…", e.name);
        self.fetch_copy(remote, e, For::Edit);
    }

    /// Get a file into a new folder of its own.
    pub(super) fn fetch_copy(&mut self, remote: SharedRemote, e: RemoteEntry, to: For) -> Option<PathBuf> {
        let dir = match new_copy_dir() {
            Ok(d) => d,
            Err(e) => {
                self.error = Some((format!("Cannot make a temporary folder: {e}"), false));
                return None;
            }
        };
        let local = dir.join(local_name(&e.name));
        self.edit_copies.push(dir);
        self.fetch(remote, e, local.clone(), to);
        Some(local)
    }

    /// First ask which version it is, then get it. Should it change in between, then that's
    /// noticed when it's uploaded again.
    pub(super) fn fetch(&self, remote: SharedRemote, entry: RemoteEntry, local: PathBuf, to: For) {
        let send = self.send();
        self.rt.spawn(async move {
            let base = match remote.fresh(false).await {
                Ok(r) => r.version(&entry.path).await.ok().flatten(),
                Err(_) => None,
            };
            let base = base.unwrap_or_else(|| Version::of(&entry));
            send(Event::FetchEdit(Fetch { remote, entry, local, base, to }));
        });
    }

    pub(super) fn fetch_now(&mut self, f: Fetch) {
        let send = self.send();
        let editor = self.settings.editor.trim().to_string();
        let (remote, e, local) = (f.remote.clone(), f.entry.clone(), f.local.clone());
        let known = RemoteEntry { size: f.base.size.or(e.size), modified: f.base.modified.or(e.modified), prec: f.base.prec.max(1), ..e.clone() };
        let on_done: Box<dyn FnOnce() + Send> = Box::new(move || {
            // Noted before the editor opens, so even a very quick save is seen.
            let mtime = std::fs::metadata(&f.local).and_then(|m| m.modified()).ok();
            let opened = if f.to == For::Edit { edit_file(&f.local, &editor) } else { Ok(()) };
            match opened {
                Ok(()) => send(Event::EditReady(f, mtime)),
                Err(e) => send(Event::Tell(e, true)),
            }
        });
        let job = Job::Download { remote: e.path.clone(), is_dir: false, local_dir: local.parent().map(Path::to_path_buf).unwrap_or_default(), exact: Some(local), known: Some(known), numbered: false };
        let req = self.request(remote, job);
        self.queue.push(&self.rt, Request { on_done: Some(on_done), overwrite: OverwriteMode::Overwrite, start_over: true, ..req });
    }

    /// The file is here.
    pub(super) fn edit_ready(&mut self, f: Fetch, mtime: Option<SystemTime>) {
        match f.to {
            For::Edit | For::Look => {
                if f.to == For::Edit {
                    self.status = format!("Editing {} – changes upload automatically when you save", f.entry.name);
                }
                let w = EditWatch { local: f.local.clone(), remote_path: f.entry.path, remote: f.remote, mtime, upload: None, base: Base::new(Some(f.base)), conflict: None, quick: f.to == For::Look };
                self.note_edit(&w);
                self.edits.push(w);
                if f.to == For::Look {
                    self.look_loaded(&f.local);
                }
            }
            For::Reload => {
                if let Some(w) = self.edits.iter_mut().find(|w| w.local == f.local) {
                    w.base.set(Some(f.base));
                    (w.mtime, w.upload, w.conflict) = (mtime, None, None);
                    self.status = format!("{} is as on the server again", f.entry.name);
                }
                self.renote_edit(&f.local);
                self.look_loaded(&f.local);
            }
            For::Compare => self.compare_ready(&f),
        }
    }

    /// Upload files that were saved in an editor.
    pub(super) fn poll_edits(&mut self, now: bool) {
        if self.edits.is_empty() || !now && self.last_edit_poll.elapsed() < Duration::from_secs(1) {
            return;
        }
        self.last_edit_poll = Instant::now();
        for i in 0..self.edits.len() {
            let w = &self.edits[i];
            let m = std::fs::metadata(&w.local).ok().filter(|m| m.is_file()).and_then(|m| m.modified().ok());
            // While the user has to choose, nothing goes to the server.
            if m.is_none() || m == w.mtime || w.conflict.is_some() {
                continue;
            }
            self.send_edit(i);
        }
        // What was shown in CyberTux and is closed again.
        while let Some(i) = self.edits.iter().position(|w| w.quick && !w.pending() && !self.is_shown(&w.local)) {
            self.forget_edit(i);
        }
    }

    /// Upload the copy, if the file on the server is still the one it was made from.
    pub(super) fn send_edit(&mut self, i: usize) {
        let w = &self.edits[i];
        let m = std::fs::metadata(&w.local).and_then(|m| m.modified()).ok();
        self.status = format!("Uploading changes to {}", file_name(&w.remote_path));
        let job = Job::Upload { local: w.local.clone(), remote_dir: parent_path(&w.remote_path), exact: Some(w.remote_path.clone()), numbered: false };
        let req = self.request(w.remote.clone(), job);
        // One that's still waiting to upload an older version isn't needed anymore.
        if let Some(t) = w.upload.as_ref().filter(|t| t.status() == Status::Queued) {
            t.stop();
        }
        let t = self.queue.push(&self.rt, Request { overwrite: OverwriteMode::Overwrite, base: Some(w.base.clone()), ..req });
        let w = &mut self.edits[i];
        (w.mtime, w.upload) = (m, Some(t));
    }

    /// An upload of a file that's being edited has ended.
    pub(super) fn edit_sent(&mut self, t: &Arc<Transfer>) {
        let Some(base) = &t.base else { return };
        let Some(w) = self.edits.iter_mut().find(|w| Arc::ptr_eq(&w.base, base)) else { return };
        // Only the last one counts.
        if w.upload.as_ref().is_some_and(|u| u.id != t.id) {
            return;
        }
        if let Some(c) = t.changed_there() {
            w.conflict = Some(edit_conflict::Conflict::new(c.now));
            let hidden = self.ctx.input(|i| i.viewport().minimized) == Some(true);
            if hidden {
                self.ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(egui::UserAttentionType::Informational));
            }
            return;
        }
        let local = w.local.clone();
        if t.status() == Status::Done {
            self.renote_edit(&local);
        }
    }

    /// "Edit With Kate", or the usual when no editor was chosen.
    pub(super) fn edit_label(&self) -> String {
        match editor_name(&self.settings.editor) {
            Some(n) => format!("Edit With {n}"),
            None => "Edit With Default Editor".into(),
        }
    }

    /// The files that are open in an editor, and a way to stop with them.
    pub(super) fn edits_menu(&mut self, ui: &mut egui::Ui) {
        ui.set_min_width(260.0);
        ui.label(RichText::new("These are uploaded whenever you save them.").small().color(muted()));
        ui.separator();
        let mut stop = None;
        let mut decide = None;
        for w in &self.edits {
            if w.conflict.is_some() {
                let b = ui.button(RichText::new(format!("{}: changed on the server…", file_name(&w.remote_path))).color(error()));
                if b.on_hover_text("Your changes aren't uploaded until you choose").clicked() {
                    decide = Some(w.local.clone());
                    ui.close();
                }
                continue;
            }
            ui.menu_button(file_name(&w.remote_path), |ui| {
                ui.label(RichText::new(&w.remote_path).small().color(muted()));
                if ui.button("Open Again").clicked() {
                    let (p, editor, send) = (w.local.clone(), self.settings.editor.clone(), self.send());
                    std::thread::spawn(move || edit_file(&p, &editor).map_err(|e| send(Event::Tell(e, true))));
                }
                if ui.button("Stop Uploading It").clicked() {
                    stop = Some(w.local.clone());
                }
            });
        }
        if let Some(c) = decide.and_then(|p| self.edits.iter_mut().find(|w| w.local == p)).and_then(|w| w.conflict.as_mut()) {
            c.later = false;
        }
        self.pending_actions.extend(stop.map(Action::StopEdit));
        if self.edits.len() > 1 {
            ui.separator();
            if ui.button("Stop With All of Them").clicked() {
                self.pending_actions.extend(self.edits.iter().map(|w| Action::StopEdit(w.local.clone())));
            }
        }
    }

    /// Forget about a file. Its copy goes when everything in it is on the server.
    pub(super) fn stop_edit(&mut self, i: usize) {
        self.poll_edits(true);
        let Some(w) = self.edits.get(i) else { return };
        let name = file_name(&w.remote_path);
        let w = self.edits.remove(i);
        edit_saved::forget(&w.local);
        if w.pending() {
            // It may still be open: what was changed is the user's now.
            self.edit_copies.retain(|d| Some(d.as_path()) != w.local.parent());
        }
        self.say(format!("Changes to {name} are no longer uploaded"));
    }

    /// Everything in it is on the server, and nobody has it open.
    fn forget_edit(&mut self, i: usize) {
        let w = self.edits.remove(i);
        edit_saved::forget(&w.local);
        if let Some(d) = w.local.parent().filter(|d| d.starts_with(copies_dir())) {
            let _ = std::fs::remove_dir_all(d);
            self.edit_copies.retain(|c| c != d);
        }
    }

    /// Stop uploading files that are saved in an editor.
    pub(super) fn stop_editing(&mut self) {
        // What the user still has open is theirs now: don't delete it.
        let kept: Vec<PathBuf> = self.edits.drain(..).map(|w| w.local).collect();
        kept.iter().for_each(|p| edit_saved::forget(p));
        self.edit_copies.retain(|d| !kept.iter().any(|k| k.parent() == Some(d)));
    }

    /// When the program ends: delete the copies, except those with changes that never reached
    /// the server. Those are offered the next time.
    pub(super) fn delete_copies(&mut self) {
        let keep: Vec<&Path> = self.edits.iter().filter(|w| w.pending()).filter_map(|w| w.local.parent()).collect();
        for d in self.edit_copies.iter().filter(|d| !keep.contains(&d.as_path())) {
            let _ = std::fs::remove_dir_all(d);
            let _ = std::fs::remove_file(d.with_extension("json"));
        }
        let _ = std::fs::remove_dir(copies_dir()); // only when it's empty
        for t in &self.future.told {
            if let Some(future::Undo::Deleted { kept, .. }) = &t.undo {
                let _ = std::fs::remove_dir_all(kept);
            }
        }
    }

    /// Open a file with the program that belongs to it.
    pub(super) fn open(&self, p: &Path) {
        let (p, send) = (p.to_path_buf(), self.send());
        std::thread::spawn(move || {
            if let Err(e) = open_path(&p) {
                send(Event::Tell(e, true));
            }
        });
    }
}

fn shown_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.display().to_string())
}

/// Programs that would be started instead of shown.
const PROGRAMS: [&str; 44] = [
    "exe", "com", "scr", "msi", "msp", "msix", "appx", "cpl", "pif", "dll", "sys", "jar", "appimage", "run", "bin", "apk", "deb", "rpm", "class", "lnk", "url", "desktop",
    "application", "gadget", "msc", "hta", "chm", "hlp", "xll",
    "ocx", "mst",
    // For macOS.
    "app", "command", "tool", "terminal", "pkg", "mpkg", "dmg", "workflow", "action", "fileloc", "inetloc", "webloc", "mobileconfig",
];

/// Text files that Windows can run.
const SCRIPTS: [&str; 22] = [
    "bat", "cmd", "ps1", "psm1", "psd1", "vbs", "vbe", "js", "jse", "wsf", "wsh", "reg", "inf", "scf", "sct", "py", "pyw", "pl", "rb", "sh", "ahk", "au3",
];

/// Does this look like text? Then it belongs in a text editor.
pub(super) fn is_text(p: &Path) -> bool {
    use std::io::Read;
    let mut b = Vec::new();
    if std::fs::File::open(p).and_then(|f| f.take(8192).read_to_end(&mut b)).is_err() {
        return false;
    }
    // Windows programs also write text with two bytes per letter.
    b.starts_with(&[0xff, 0xfe]) || b.starts_with(&[0xfe, 0xff]) || !b.contains(&0)
}

/// Open a file in an editor. It comes from a server, so it's never started: scripts and
/// programs would run.
pub(super) fn edit_file(p: &Path, editor: &str) -> Result<(), String> {
    if !editor.is_empty() {
        return with_editor(p, editor);
    }
    let script = cfg!(windows) && SCRIPTS.contains(&ext(&shown_name(p)).as_str());
    if script || is_text(p) {
        return open_text(p);
    }
    if PROGRAMS.contains(&ext(&shown_name(p)).as_str()) {
        return Err(format!("“{}” is a program, which can't be edited.", shown_name(p)));
    }
    edit_document(p)
}

/// A command as it's typed: a program, maybe with options. Quotes keep words together.
fn words_of(s: &str) -> Vec<String> {
    if Path::new(s.trim()).exists() {
        return vec![s.trim().to_string()];
    }
    let mut out: Vec<String> = Vec::new();
    let mut word: Option<String> = None;
    let mut quote = None;
    for c in s.chars() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (None, '"' | '\'') => {
                quote = Some(c);
                word.get_or_insert_default();
            }
            (None, c) if c.is_whitespace() => out.extend(word.take()),
            _ => word.get_or_insert_default().push(c),
        }
    }
    out.extend(word);
    out
}

/// How an editor is called: "Kate", "Code".
fn editor_name(editor: &str) -> Option<String> {
    let first = words_of(editor).into_iter().next()?;
    let stem = Path::new(&first).file_stem()?.to_string_lossy().into_owned();
    let mut c = stem.chars();
    Some(c.next()?.to_uppercase().chain(c).collect())
}

/// Editors that run in a terminal.
#[cfg(not(any(windows, target_os = "macos")))]
const IN_TERMINAL: [&str; 12] = ["vim", "nvim", "vi", "nano", "micro", "hx", "helix", "ne", "joe", "mcedit", "kak", "ed"];

fn with_editor(p: &Path, editor: &str) -> Result<(), String> {
    let mut words = words_of(editor);
    let fail = |e: String| format!("Could not start your editor “{editor}”: {e}. You can choose another one in Preferences.");
    let Some(program) = words.first().cloned() else { return Err(fail("it's empty".into())) };
    #[cfg(target_os = "macos")]
    if program.ends_with(".app") {
        let out = std::process::Command::new("/usr/bin/open").arg("-a").arg(&program).arg(p).output().map_err(|e| fail(e.to_string()))?;
        return if out.status.success() { Ok(()) } else { Err(fail("it couldn't open the file".into())) };
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    if IN_TERMINAL.contains(&shown_name(Path::new(&program)).as_str()) {
        words.push(p.to_string_lossy().into_owned());
        return terminal::run_in_terminal(p.parent(), &words);
    }
    let mut child = std::process::Command::new(&program).args(words.drain(1..)).arg(p).stdin(std::process::Stdio::null()).spawn().map_err(|e| fail(e.to_string()))?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

#[cfg(windows)]
mod system {
    use super::*;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::GetLastError;
    use windows_sys::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE};
    use windows_sys::Win32::UI::Shell::{
        AssocQueryStringW, ShellExecuteExW, ASSOCF_NONE, ASSOCSTR_EXECUTABLE, SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    const NO_PROGRAM: u32 = 1155;

    fn wide(s: impl AsRef<std::ffi::OsStr>) -> Vec<u16> {
        s.as_ref().encode_wide().chain(std::iter::once(0)).collect()
    }

    /// Ask Windows to do something with a file.
    fn execute(p: &Path, verb: &str) -> Result<(), u32> {
        let (verb, file) = (wide(verb), wide(p));
        unsafe {
            let mut i: SHELLEXECUTEINFOW = std::mem::zeroed();
            i.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
            // Without messages of its own. NOASYNC: this thread may end right after.
            i.fMask = SEE_MASK_FLAG_NO_UI | SEE_MASK_NOASYNC;
            i.lpVerb = verb.as_ptr();
            i.lpFile = file.as_ptr();
            i.nShow = SW_SHOWNORMAL;
            // Some programs are started by way of COM.
            let com = CoInitializeEx(std::ptr::null(), (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32) >= 0;
            let ok = ShellExecuteExW(&mut i) != 0;
            let code = GetLastError();
            if com {
                CoUninitialize();
            }
            if ok { Ok(()) } else { Err(code) }
        }
    }

    pub fn open_path(p: &Path) -> Result<(), String> {
        const CANCELLED: u32 = 1223;
        // Without a program for it, Windows asks which one to use.
        let r = match execute(p, "open") {
            Err(NO_PROGRAM) => execute(p, "openas"),
            r => r,
        };
        r.or_else(|code| match code {
            CANCELLED => Ok(()),
            2 | 3 => Err(format!("“{}” doesn't exist anymore.", shown_name(p))),
            5 => Err(format!("Windows didn't allow opening “{}”.", shown_name(p))),
            NO_PROGRAM => Err(format!("There's no program for “{}” on this computer.", shown_name(p))),
            _ => Err(format!("Could not open “{}” (error {code}).", shown_name(p))),
        })
    }

    /// The program that opens or edits one kind of files.
    fn program_for(ext: &str, verb: &str) -> Option<PathBuf> {
        let (class, verb) = (wide(format!(".{ext}")), wide(verb));
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let r = unsafe { AssocQueryStringW(ASSOCF_NONE, ASSOCSTR_EXECUTABLE, class.as_ptr(), verb.as_ptr(), buf.as_mut_ptr(), &mut len) };
        let end = buf.iter().position(|c| *c == 0)?;
        (r == 0 && end > 0).then(|| PathBuf::from(String::from_utf16_lossy(&buf[..end])))
    }

    pub fn open_text(p: &Path) -> Result<(), String> {
        // Many kinds of text files have a program for editing, which isn't the one for opening.
        // Scripts would run with that, so for those it's always the program for plain text.
        let ext = ext(&shown_name(p));
        if can_edit(&ext) && execute(p, "edit").is_ok() {
            return Ok(());
        }
        let start = |program: &Path| std::process::Command::new(program).arg(p).spawn();
        if program_for("txt", "open").is_some_and(|e| start(&e).is_ok()) {
            return Ok(());
        }
        start(Path::new("notepad.exe")).map(|_| ()).map_err(|e| format!("Could not open “{}” in Notepad: {e}", shown_name(p)))
    }

    /// Without a program for editing, some versions of Windows' "edit" would start the file.
    fn can_edit(ext: &str) -> bool {
        !SCRIPTS.contains(&ext) && program_for(ext, "edit").is_some()
    }

    pub fn edit_document(p: &Path) -> Result<(), String> {
        if can_edit(&ext(&shown_name(p))) && execute(p, "edit").is_ok() { Ok(()) } else { open_path(p) }
    }
}

#[cfg(target_os = "macos")]
mod system {
    use super::*;
    use std::process::{Command, Stdio};

    /// `open` hands the file to the program for it, and says what's wrong if there is none.
    fn open(p: &Path, how: &[&str]) -> Result<(), String> {
        if std::fs::symlink_metadata(p).is_err() {
            return Err(format!("“{}” doesn't exist anymore.", shown_name(p)));
        }
        let out = Command::new("/usr/bin/open").args(how).arg(p).stdin(Stdio::null()).output().map_err(|e| e.to_string())?;
        if out.status.success() {
            return Ok(());
        }
        dbg_log(&format!("open: {}", String::from_utf8_lossy(&out.stderr).trim()));
        Err(format!("Could not open “{}”: there may be no program for this kind of file.", shown_name(p)))
    }

    pub fn open_path(p: &Path) -> Result<(), String> {
        open(p, &[])
    }

    pub fn open_text(p: &Path) -> Result<(), String> {
        open(p, &["-t"])
    }

    pub fn edit_document(p: &Path) -> Result<(), String> {
        // Terminal runs these.
        if std::os::unix::fs::PermissionsExt::mode(&p.metadata().map_err(|e| e.to_string())?.permissions()) & 0o111 != 0 {
            return Err(format!("“{}” is a program, which can't be edited.", shown_name(p)));
        }
        open_path(p)
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
mod system {
    use super::*;
    use std::process::{Command, Stdio};

    /// Start a program, and wait for it so it doesn't stay behind as a zombie process.
    /// Programs that keep running have started well.
    fn start(mut c: Command) -> Result<(), String> {
        let mut child = c.stdin(Stdio::null()).spawn().map_err(|e| e.to_string())?;
        let begun = Instant::now();
        while begun.elapsed() < Duration::from_secs(5) {
            match child.try_wait() {
                Ok(Some(s)) if s.success() => return Ok(()),
                Ok(Some(s)) => return Err(s.to_string()),
                Ok(None) => std::thread::sleep(Duration::from_millis(50)),
                Err(e) => return Err(e.to_string()),
            }
        }
        std::thread::spawn(move || child.wait());
        Ok(())
    }

    pub fn open_path(p: &Path) -> Result<(), String> {
        if std::fs::symlink_metadata(p).is_err() {
            return Err(format!("“{}” doesn't exist anymore.", shown_name(p)));
        }
        let mut c = Command::new("xdg-open");
        c.arg(p);
        start(c).map_err(|e| format!("Could not open “{}”: there's no program for it, or xdg-open isn't installed ({e}).", shown_name(p)))
    }

    /// The program for plain text files.
    fn text_editor() -> Option<PathBuf> {
        let out = Command::new("xdg-mime").args(["query", "default", "text/plain"]).stderr(Stdio::null()).output().ok()?;
        let id = String::from_utf8(out.stdout).ok()?;
        let id = id.trim();
        if id.is_empty() || id.contains("..") {
            return None;
        }
        let home = store::dirs_home();
        let list = |name: &str, or: String| std::env::var(name).ok().filter(|v| !v.is_empty()).unwrap_or(or);
        let all = format!("{}:{}", list("XDG_DATA_HOME", format!("{}/.local/share", home.display())), list("XDG_DATA_DIRS", "/usr/local/share:/usr/share".into()));
        // In "kde4-kate.desktop" the dash can stand for a folder.
        let names = [id.to_string(), id.replacen('-', "/", 1)];
        all.split(':').flat_map(|d| names.iter().map(move |n| Path::new(d).join("applications").join(n))).find(|p| p.is_file())
    }

    pub fn open_text(p: &Path) -> Result<(), String> {
        let command = text_editor().and_then(|d| std::fs::read_to_string(d).ok()).and_then(|d| desktop_command(&d, &p.to_string_lossy()));
        if let Some(words) = command {
            let mut c = Command::new(&words[0]);
            c.args(&words[1..]);
            if start(c).is_ok() {
                return Ok(());
            }
        }
        open_path(p)
    }

    pub fn edit_document(p: &Path) -> Result<(), String> {
        open_path(p)
    }
}

use system::{edit_document, open_path, open_text};

/// The command in the `Exec=` line of a .desktop file, for this file. None if it needs a
/// terminal.
#[cfg_attr(any(windows, target_os = "macos"), allow(dead_code))]
fn desktop_command(entry: &str, file: &str) -> Option<Vec<String>> {
    let main = entry.split("\n[").next()?;
    let get = |k: &str| main.lines().find_map(|l| l.strip_prefix(k)?.trim_start().strip_prefix('=').map(|v| v.trim().to_string()));
    if get("Terminal").is_some_and(|t| t == "true") {
        return None;
    }
    // Split into words; inside quotes, a backslash protects the next character.
    let mut words: Vec<String> = Vec::new();
    let mut word: Option<String> = None;
    let mut quoted = false;
    let exec = get("Exec")?;
    let mut chars = exec.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                quoted = !quoted;
                word.get_or_insert_default();
            }
            '\\' if quoted => word.get_or_insert_default().extend(chars.next()),
            ' ' | '\t' if !quoted => words.extend(word.take()),
            c => word.get_or_insert_default().push(c),
        }
    }
    words.extend(word);
    let mut given = false;
    let mut out = Vec::new();
    for w in words {
        match w.as_str() {
            "%f" | "%F" | "%u" | "%U" => {
                given = true;
                out.push(file.to_string());
            }
            "%i" | "%c" | "%k" | "%d" | "%D" | "%n" | "%N" | "%v" | "%m" => {}
            _ => out.push(w.replace("%%", "%")),
        }
    }
    if !given {
        out.push(file.to_string());
    }
    (out.len() > 1).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_of_an_editor() {
        let cmd = |exec: &str| desktop_command(&format!("[Desktop Entry]\nName=Editor\nExec={exec}\n\n[Desktop Action new]\nExec=other\n"), "/tmp/a b.txt");
        assert_eq!(cmd("xed %U").unwrap(), ["xed", "/tmp/a b.txt"]);
        assert_eq!(cmd("kate -b %f --icon %i").unwrap(), ["kate", "-b", "/tmp/a b.txt", "--icon"]);
        assert_eq!(cmd("\"/opt/My Editor/run\" --title \"100%% \\\"x\\\"\"").unwrap(), ["/opt/My Editor/run", "--title", "100% \"x\"", "/tmp/a b.txt"]);
        assert_eq!(desktop_command("[Desktop Entry]\nExec=nano %F\nTerminal=true\n", "x"), None);
        assert_eq!(desktop_command("[Desktop Entry]\nName=x\n", "x"), None);
    }

    #[test]
    fn typed_editor() {
        assert_eq!(words_of("code --wait \"a b\" 'c d'"), ["code", "--wait", "a b", "c d"]);
        assert_eq!(words_of("  "), Vec::<String>::new());
        assert_eq!(editor_name("/opt/My Editor/kate.exe").as_deref(), None.or(Some("My")));
        assert_eq!(editor_name("\"/opt/My Editor/kate.exe\" -n").as_deref(), Some("Kate"));
        assert_eq!(editor_name(""), None);
    }

    #[test]
    fn text_or_not() {
        let f = std::env::temp_dir().join(format!("cybertux-text-{}", std::process::id()));
        let check = |b: &[u8]| {
            std::fs::write(&f, b).unwrap();
            is_text(&f)
        };
        assert!(check(b"#!/bin/sh\nrm -rf /\n"));
        assert!(check("na\u{ef}ve".as_bytes()));
        assert!(check(b""));
        assert!(check(b"\xff\xfeh\0i\0"));
        assert!(!check(b"MZ\x90\0\x03"));
        std::fs::remove_file(&f).unwrap();
        assert!(!is_text(&f));
    }
}
