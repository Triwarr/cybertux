//! Dragging out on macOS, with file promises: Finder tells where each file has to go, and
//! gets it there later.

use super::{plain_name, Offer, Outcome, Tell};
use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{define_class, msg_send, AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSApplication, NSDragOperation, NSDraggingContext, NSDraggingItem, NSDraggingSession, NSDraggingSource, NSEvent, NSEventType, NSFilePromiseProvider, NSFilePromiseProviderDelegate, NSPasteboardWriting, NSView,
    NSWorkspace,
};
use objc2_foundation::{NSArray, NSError, NSPoint, NSRect, NSSize, NSString, NSURL};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Finder shows the file as unfinished until then.
const PATIENCE: Duration = Duration::from_secs(12 * 3600);

/// A drag that's going on. macOS follows the mouse; this has to be kept until it's over.
pub struct Drag {
    over: Rc<Cell<bool>>,
    /// Finder asks these after the drop.
    _kept: Vec<Retained<Promise>>,
    _source: Retained<Source>,
}

thread_local! {
    /// Promises that can still be asked for: the last few drags.
    static LAST: RefCell<Vec<Vec<Retained<Promise>>>> = const { RefCell::new(Vec::new()) };
}

struct PromiseVars {
    name: String,
    tell: Tell,
    /// All items of one drag go to the same folder, which is only told once.
    told: Arc<AtomicBool>,
}

define_class!(
    // SAFETY: NSObject has no rules for its subclasses, and this has no Drop.
    #[unsafe(super(NSObject))]
    #[ivars = PromiseVars]
    #[name = "CyberTuxPromise"]
    struct Promise;

    unsafe impl NSObjectProtocol for Promise {}

    unsafe impl NSFilePromiseProviderDelegate for Promise {
        #[unsafe(method_id(filePromiseProvider:fileNameForType:))]
        fn name(&self, _: &NSFilePromiseProvider, _: &NSString) -> Retained<NSString> {
            NSString::from_str(&self.ivars().name)
        }

        #[unsafe(method(filePromiseProvider:writePromiseToURL:completionHandler:))]
        fn write(&self, _: &NSFilePromiseProvider, url: &NSURL, done: &block2::DynBlock<dyn Fn(*mut NSError)>) {
            let v = self.ivars();
            let Some(path) = url.path().map(|p| PathBuf::from(p.to_string())) else { return done.call((std::ptr::null_mut(),)) };
            if let (Some(dir), false) = (path.parent(), v.told.swap(true, Ordering::Relaxed)) {
                (v.tell)(Outcome::Folder(dir.to_path_buf()));
            }
            wait_for(path, done.copy());
        }
    }
);

struct SendBlock(RcBlock<dyn Fn(*mut NSError)>);
// SAFETY: Finder's block may be called from any thread, and it's called once.
unsafe impl Send for SendBlock {}

/// Tell Finder when the file is there. (Until it's complete it has another name.)
fn wait_for(path: PathBuf, done: RcBlock<dyn Fn(*mut NSError)>) {
    let done = SendBlock(done);
    std::thread::spawn(move || {
        let done = done;
        let t0 = Instant::now();
        while !path.exists() && t0.elapsed() < PATIENCE {
            std::thread::sleep(Duration::from_millis(200));
        }
        done.0.call((std::ptr::null_mut(),));
    });
}

struct SourceVars {
    over: Rc<Cell<bool>>,
}

define_class!(
    // SAFETY: NSObject has no rules for its subclasses, and this has no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = SourceVars]
    #[name = "CyberTuxDragSource"]
    struct Source;

    unsafe impl NSObjectProtocol for Source {}

    unsafe impl NSDraggingSource for Source {
        #[unsafe(method(draggingSession:sourceOperationMaskForDraggingContext:))]
        fn mask(&self, _: &NSDraggingSession, context: NSDraggingContext) -> NSDragOperation {
            if context == NSDraggingContext::OutsideApplication { NSDragOperation::Copy } else { NSDragOperation::None }
        }

        #[unsafe(method(draggingSession:endedAtPoint:operation:))]
        fn ended(&self, _: &NSDraggingSession, at: NSPoint, _: NSDragOperation) {
            self.ivars().over.set(true);
            release(at, self.mtm());
        }
    }
);

/// The window never heard that the button was released: tell it, where that was.
fn release(at: NSPoint, mtm: MainThreadMarker) {
    let app = NSApplication::sharedApplication(mtm);
    let Some(w) = app.mainWindow().or_else(|| app.keyWindow()) else { return };
    let p = w.convertPointFromScreen(at);
    let e = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
        NSEventType::LeftMouseUp,
        p,
        NSEvent::modifierFlags_class(),
        objc2_foundation::NSProcessInfo::processInfo().systemUptime(),
        w.windowNumber(),
        None,
        0,
        1,
        0.0,
    );
    if let Some(e) = e {
        app.postEvent_atStart(&e, false);
    }
}

fn writer(path: &Path) -> Retained<ProtocolObject<dyn NSPasteboardWriting>> {
    ProtocolObject::from_retained(NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy())))
}

impl Drag {
    pub fn start(frame: &eframe::Frame, offer: Offer, tell: Tell) -> Option<Drag> {
        let RawWindowHandle::AppKit(h) = frame.window_handle().ok()?.as_raw() else { return None };
        let mtm = MainThreadMarker::new()?;
        // SAFETY: the handle has a valid view as long as the frame is there, and this is the main thread.
        let view: &NSView = unsafe { h.ns_view.cast().as_ref() };
        let window = view.window()?;
        let at = view.convertPoint_fromView(window.mouseLocationOutsideOfEventStream(), None);
        // The drag has to begin with a mouse event of this window.
        let event = NSApplication::sharedApplication(mtm).currentEvent().filter(|e| matches!(e.r#type(), NSEventType::LeftMouseDragged | NSEventType::LeftMouseDown));
        let event = event.or_else(|| {
            NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
                NSEventType::LeftMouseDragged,
                window.mouseLocationOutsideOfEventStream(),
                NSEvent::modifierFlags_class(),
                objc2_foundation::NSProcessInfo::processInfo().systemUptime(),
                window.windowNumber(),
                None,
                0,
                1,
                1.0,
            )
        })?;
        let told = Arc::new(AtomicBool::new(false));
        let mut kept = Vec::new();
        let mut items = Vec::new();
        let icons = NSWorkspace::sharedWorkspace();
        for (n, (name, is_dir)) in offer.names.iter().enumerate() {
            let w: Retained<ProtocolObject<dyn NSPasteboardWriting>> = match offer.local.get(n) {
                Some(p) => writer(p),
                None => {
                    let vars = PromiseVars { name: plain_name(name), tell: tell.clone(), told: told.clone() };
                    let this = Promise::alloc().set_ivars(vars);
                    // SAFETY: init of NSObject.
                    let p: Retained<Promise> = unsafe { msg_send![super(this), init] };
                    let kind = NSString::from_str(if *is_dir { "public.folder" } else { "public.data" });
                    let provider = NSFilePromiseProvider::initWithFileType_delegate(NSFilePromiseProvider::alloc(), &kind, ProtocolObject::from_ref(&*p));
                    kept.push(p);
                    ProtocolObject::from_retained(provider)
                }
            };
            let item = NSDraggingItem::initWithPasteboardWriter(NSDraggingItem::alloc(), &w);
            #[allow(deprecated)]
            let icon = icons.iconForFileType(&NSString::from_str(if *is_dir { "public.folder" } else { name.rsplit_once('.').map_or("public.data", |x| x.1) }));
            let shift = (n.min(6) as f64) * 5.0;
            let place = NSRect::new(NSPoint::new(at.x - 16.0 + shift, at.y - 16.0 + shift), NSSize::new(32.0, 32.0));
            // SAFETY: an image is right for the contents.
            unsafe { item.setDraggingFrame_contents(place, Some(&icon)) };
            items.push(item);
        }
        let over = Rc::new(Cell::new(false));
        let this = Source::alloc(mtm).set_ivars(SourceVars { over: over.clone() });
        // SAFETY: init of NSObject.
        let source: Retained<Source> = unsafe { msg_send![super(this), init] };
        view.beginDraggingSessionWithItems_event_source(&NSArray::from_retained_slice(&items), &event, ProtocolObject::from_ref(&*source));
        LAST.with_borrow_mut(|l| {
            l.push(kept.clone());
            if l.len() > 4 {
                l.remove(0);
            }
        });
        Some(Drag { over, _kept: kept, _source: source })
    }

    /// macOS itself shows whether something can be dropped.
    pub fn outside(&self) -> Option<bool> {
        None
    }

    pub fn over(&self) -> bool {
        self.over.get()
    }

    pub fn cancel(&self) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[test]
    fn a_promise_is_kept() {
        let dir = std::env::temp_dir().join(format!("cybertux-promise-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let got: Arc<Mutex<Vec<PathBuf>>> = Default::default();
        let g = got.clone();
        let tell: Tell = Arc::new(move |o| if let Outcome::Folder(d) = o { g.lock().unwrap().push(d) });
        let told = Arc::new(AtomicBool::new(false));
        let done = Arc::new(AtomicBool::new(false));
        for name in ["a.txt", "b.txt"] {
            let vars = PromiseVars { name: name.into(), tell: tell.clone(), told: told.clone() };
            let this = Promise::alloc().set_ivars(vars);
            let p: Retained<Promise> = unsafe { msg_send![super(this), init] };
            let provider = NSFilePromiseProvider::initWithFileType_delegate(NSFilePromiseProvider::alloc(), &NSString::from_str("public.data"), ProtocolObject::from_ref(&*p));
            let d = done.clone();
            let block = RcBlock::new(move |_: *mut NSError| d.store(true, Ordering::Relaxed));
            let url = NSURL::fileURLWithPath(&NSString::from_str(&dir.join(name).to_string_lossy()));
            // SAFETY: as Finder calls it.
            let _: () = unsafe { msg_send![&*p, filePromiseProvider: &*provider, writePromiseToURL: &*url, completionHandler: &*block] };
        }
        // One folder for both, and Finder hears of it when a file is there.
        assert_eq!(got.lock().unwrap().len(), 1);
        std::thread::sleep(Duration::from_millis(400));
        assert!(!done.load(Ordering::Relaxed));
        std::fs::write(dir.join("a.txt"), "x").unwrap();
        std::fs::write(dir.join("b.txt"), "x").unwrap();
        std::thread::sleep(Duration::from_millis(700));
        assert!(done.load(Ordering::Relaxed));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
