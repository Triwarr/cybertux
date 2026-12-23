//! What only macOS has: the menu at the top of the screen, and requests from the system
//! (Quit in the Dock, opening an sftp:// link).
//!
//! The menu here is the small one that every Mac program has. Without it ⌘Q would end the
//! program at once, also in the middle of a transfer.

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject, Sel};
use objc2::{class, define_class, msg_send, sel, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{NSApplication, NSEventModifierFlags, NSMenu, NSMenuItem};
use objc2_foundation::{NSActivityOptions, NSProcessInfo, NSString};
use std::sync::{Mutex, OnceLock};

/// Something the user wants, but not from a window of ours.
#[derive(Debug, Clone, PartialEq)]
pub enum Wish {
    Quit,
    About,
    Preferences,
    Update,
    NewWindow,
    Open(String),
}

static WISHES: Mutex<Vec<Wish>> = Mutex::new(Vec::new());
static CTX: OnceLock<egui::Context> = OnceLock::new();

fn wish(w: Wish) {
    crate::app::dbg_log(&format!("from macOS: {}", if let Wish::Open(_) = w { "open an address".into() } else { format!("{w:?}") }));
    WISHES.lock().unwrap_or_else(|e| e.into_inner()).push(w);
    if let Some(c) = CTX.get() {
        c.request_repaint_of(egui::ViewportId::ROOT);
    }
}

pub fn wishes() -> Vec<Wish> {
    std::mem::take(&mut *WISHES.lock().unwrap_or_else(|e| e.into_inner()))
}

define_class!(
    // SAFETY: NSObject doesn't ask anything of its subclasses, and this one has no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "CyberTuxTarget"]
    struct Target;

    unsafe impl NSObjectProtocol for Target {}

    impl Target {
        #[unsafe(method(ctQuit:))]
        fn quit(&self, _from: Option<&AnyObject>) {
            wish(Wish::Quit);
        }
        #[unsafe(method(ctAbout:))]
        fn about(&self, _from: Option<&AnyObject>) {
            wish(Wish::About);
        }
        #[unsafe(method(ctPreferences:))]
        fn preferences(&self, _from: Option<&AnyObject>) {
            wish(Wish::Preferences);
        }
        #[unsafe(method(ctUpdate:))]
        fn update(&self, _from: Option<&AnyObject>) {
            wish(Wish::Update);
        }
        #[unsafe(method(ctNewWindow:))]
        fn new_window(&self, _from: Option<&AnyObject>) {
            wish(Wish::NewWindow);
        }
        #[unsafe(method(ctQuitEvent:reply:))]
        fn quit_event(&self, _event: Option<&AnyObject>, _reply: Option<&AnyObject>) {
            wish(Wish::Quit);
        }
        #[unsafe(method(ctOpenEvent:reply:))]
        fn open_event(&self, event: Option<&AnyObject>, _reply: Option<&AnyObject>) {
            let Some(event) = event else { return };
            // SAFETY: `event` is an NSAppleEventDescriptor, and these are its methods.
            let text: Option<Retained<NSString>> = unsafe {
                let what: Option<Retained<AnyObject>> = msg_send![event, paramDescriptorForKeyword: code(b"----")];
                what.and_then(|d| msg_send![&*d, stringValue])
            };
            if let Some(t) = text.map(|t| t.to_string()).filter(|t| t.contains("://")) {
                wish(Wish::Open(t));
            }
        }
    }
);

/// Apple's four-letter codes.
fn code(c: &[u8; 4]) -> u32 {
    u32::from_be_bytes(*c)
}

/// The one object that gets all of this. It stays as long as the program runs.
fn target(mtm: MainThreadMarker) -> &'static Target {
    thread_local!(static T: std::cell::OnceCell<&'static Target> = const { std::cell::OnceCell::new() });
    T.with(|t| {
        *t.get_or_init(|| {
            let this = Target::alloc(mtm).set_ivars(());
            // SAFETY: this is how an NSObject is made.
            let made: Retained<Target> = unsafe { msg_send![super(this), init] };
            // SAFETY: into_raw gives a valid pointer, and it's never released.
            unsafe { &*Retained::into_raw(made) }
        })
    })
}

fn on_event(mtm: MainThreadMarker, class: &[u8; 4], id: &[u8; 4], then: Sel) {
    // SAFETY: a method of NSAppleEventManager with the types it expects; the target never goes away.
    unsafe {
        let manager: Retained<AnyObject> = msg_send![class!(NSAppleEventManager), sharedAppleEventManager];
        let _: () = msg_send![&*manager, setEventHandler: target(mtm), andSelector: then, forEventClass: code(class), andEventID: code(id)];
    }
}

/// Before the window opens: the link that started the program comes very early.
pub fn before_start() {
    if let Some(mtm) = MainThreadMarker::new() {
        on_event(mtm, b"GURL", b"GURL", sel!(ctOpenEvent:reply:));
    }
}

/// When the program runs. (macOS puts its own way to quit in place at the start.)
pub fn started(ctx: &egui::Context) {
    let _ = CTX.set(ctx.clone());
    let Some(mtm) = MainThreadMarker::new() else { return };
    on_event(mtm, b"GURL", b"GURL", sel!(ctOpenEvent:reply:));
    on_event(mtm, b"aevt", b"quit", sel!(ctQuitEvent:reply:));
    menu(mtm);
}

fn menu(mtm: MainThreadMarker) {
    let app = NSApplication::sharedApplication(mtm);
    let bar = NSMenu::new(mtm);
    let command = NSEventModifierFlags::Command;
    // For `ours`, the target is told; for the rest macOS finds who can do it: the program or
    // the window in front.
    let add = |menu: &NSMenu, title: &str, action: Sel, key: &str, mods: NSEventModifierFlags, ours: bool| {
        let (title, key) = (NSString::from_str(title), NSString::from_str(key));
        // SAFETY: the target has these methods, and the others are standard ones of AppKit.
        unsafe {
            let i = NSMenuItem::initWithTitle_action_keyEquivalent(mtm.alloc(), &title, Some(action), &key);
            i.setKeyEquivalentModifierMask(mods);
            if ours {
                i.setTarget(Some(target(mtm)));
            }
            menu.addItem(&i);
        }
    };
    let line = |menu: &NSMenu| menu.addItem(&NSMenuItem::separatorItem(mtm));
    let sub = |bar: &NSMenu, title: &str| {
        let (title, head) = (NSString::from_str(title), NSMenuItem::new(mtm));
        let m = NSMenu::initWithTitle(mtm.alloc(), &title);
        head.setTitle(&title);
        head.setSubmenu(Some(&m));
        bar.addItem(&head);
        m
    };

    let m = sub(&bar, "CyberTux");
    add(&m, "About CyberTux", sel!(ctAbout:), "", command, true);
    add(&m, "Download Latest Version…", sel!(ctUpdate:), "", command, true);
    line(&m);
    add(&m, "Preferences…", sel!(ctPreferences:), ",", command, true);
    line(&m);
    let services = sub(&m, "Services");
    line(&m);
    add(&m, "Hide CyberTux", sel!(hide:), "h", command, false);
    add(&m, "Hide Others", sel!(hideOtherApplications:), "h", command | NSEventModifierFlags::Option, false);
    add(&m, "Show All", sel!(unhideAllApplications:), "", command, false);
    line(&m);
    add(&m, "Quit CyberTux", sel!(ctQuit:), "q", command, true);

    let w = sub(&bar, "Window");
    add(&w, "New Browser", sel!(ctNewWindow:), "n", command, true);
    line(&w);
    add(&w, "Minimize", sel!(performMiniaturize:), "m", command, false);
    add(&w, "Zoom", sel!(performZoom:), "", command, false);
    add(&w, "Close", sel!(performClose:), "w", command, false);
    line(&w);
    add(&w, "Bring All to Front", sel!(arrangeInFront:), "", command, false);

    app.setServicesMenu(Some(&services));
    app.setWindowsMenu(Some(&w));
    app.setMainMenu(Some(&bar));
}

/// What the program is doing for the user, even when its window can't be seen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Busy {
    No,
    /// Waiting for changes in files, which have to be uploaded.
    Watching,
    /// The Mac shouldn't go to sleep by itself either.
    Transferring,
}

/// macOS slows down programs that nobody looks at, unless they say what they're doing.
pub fn busy(now: Busy) {
    type Told = Option<Retained<ProtocolObject<dyn NSObjectProtocol>>>;
    thread_local!(static TOLD: std::cell::RefCell<(Busy, Told)> = const { std::cell::RefCell::new((Busy::No, None)) });
    TOLD.with_borrow_mut(|(before, told)| {
        if *before == now {
            return;
        }
        crate::app::dbg_log(&format!("busy: {now:?}"));
        let info = NSProcessInfo::processInfo();
        let new = match now {
            Busy::No => None,
            Busy::Watching => Some((NSActivityOptions::UserInitiatedAllowingIdleSystemSleep, "Watching files for changes")),
            Busy::Transferring => Some((NSActivityOptions::UserInitiated, "Transferring files")),
        };
        let new = new.map(|(how, why)| info.beginActivityWithOptions_reason(how, &NSString::from_str(why)));
        if let Some(t) = std::mem::replace(told, new) {
            // SAFETY: it comes from beginActivityWithOptions_reason, and is ended only once.
            unsafe { info.endActivity(&t) };
        }
        *before = now;
    });
}

/// The program's own folder, when it runs from one: /Applications/CyberTux.app
pub fn bundle() -> Option<std::path::PathBuf> {
    bundle_of(&crate::update::program()?)
}

fn bundle_of(exe: &std::path::Path) -> Option<std::path::PathBuf> {
    let (macos, contents, app) = (exe.parent()?, exe.parent()?.parent()?, exe.parent()?.parent()?.parent()?);
    (macos.file_name()? == "MacOS" && contents.file_name()? == "Contents" && app.extension()? == "app").then(|| app.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn which_app() {
        assert_eq!(bundle_of(Path::new("/Applications/CyberTux.app/Contents/MacOS/cybertux")).as_deref(), Some(Path::new("/Applications/CyberTux.app")));
        assert_eq!(bundle_of(Path::new("/Users/me/cybertux/target/release/cybertux")), None);
    }

    #[test]
    fn codes() {
        assert_eq!(code(b"GURL"), 0x4755_524c);
    }
}
