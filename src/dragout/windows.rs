//! Dragging out on Windows, with OLE.
//!
//! The other program gets a list of files. For items on a server those are files that don't
//! exist yet: only when it asks for them after the drop, they're downloaded. Explorer does
//! that in the background, because we say that it can take long.
//!
//! All of this happens in a thread of its own, so the window goes on working.

use super::{Offer, Outcome, Tell};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::cell::Cell;
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::core::{implement, Ref, Result, BOOL, HRESULT};
use windows::Win32::Foundation::{
    DATA_S_SAMEFORMATETC, DRAGDROP_S_CANCEL, DRAGDROP_S_DROP, DRAGDROP_S_USEDEFAULTCURSORS, DV_E_FORMATETC, E_NOTIMPL, HGLOBAL, HWND, LPARAM, OLE_E_ADVISENOTSUPPORTED, POINT, S_OK, WPARAM,
};
use windows::Win32::System::Com::{
    IAdviseSink, IBindCtx, IDataObject, IDataObject_Impl, IEnumFORMATETC, IEnumSTATDATA, DATADIR_GET, DVASPECT_CONTENT, FORMATETC, STGMEDIUM, STGMEDIUM_0, TYMED_HGLOBAL,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE, GMEM_ZEROINIT};
use windows::Win32::System::Ole::{DoDragDrop, IDropSource, IDropSource_Impl, OleInitialize, OleUninitialize, CF_HDROP, DROPEFFECT, DROPEFFECT_COPY};
use windows::Win32::System::SystemServices::{MK_LBUTTON, MODIFIERKEYS_FLAGS};
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, GetKeyboardState, SetKeyboardState, VK_LBUTTON, VK_RBUTTON};
use windows::Win32::UI::Shell::{IDataObjectAsyncCapability, IDataObjectAsyncCapability_Impl, SHCreateStdEnumFmtEtc, DROPFILES};
use windows::Win32::UI::WindowsAndMessaging::{DispatchMessageW, GetSystemMetrics, GetWindowThreadProcessId, PeekMessageW, PostMessageW, TranslateMessage, MSG, PM_REMOVE, SM_SWAPBUTTON, WM_LBUTTONUP};

/// Longest time for the other program to fetch everything.
const PATIENCE: Duration = Duration::from_secs(24 * 3600);

const GOING: u8 = 0;
const OVER: u8 = 1;

pub struct Drag {
    stop: Arc<AtomicBool>,
    state: Arc<AtomicU8>,
}

impl Drag {
    pub fn start(frame: &eframe::Frame, offer: Offer, tell: Tell) -> Option<Drag> {
        let RawWindowHandle::Win32(h) = frame.window_handle().ok()?.as_raw() else { return None };
        let window = h.hwnd.get();
        let (stop, state) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicU8::new(GOING)));
        let (s, t) = (stop.clone(), state.clone());
        std::thread::spawn(move || {
            run(window, offer, tell, s);
            t.store(OVER, Ordering::Relaxed);
        });
        Some(Drag { stop, state })
    }

    /// Windows itself shows whether something can be dropped.
    pub fn outside(&self) -> Option<bool> {
        None
    }

    pub fn over(&self) -> bool {
        self.state.load(Ordering::Relaxed) == OVER
    }

    pub fn cancel(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn run(window: isize, offer: Offer, tell: Tell, stop: Arc<AtomicBool>) {
    let hwnd = HWND(window as *mut _);
    let dropped = Arc::new(AtomicBool::new(false));
    unsafe {
        if OleInitialize(None).is_err() {
            return;
        }
        // The button was pressed in our window: only its thread knows, unless they share that.
        let (theirs, mine) = (GetWindowThreadProcessId(hwnd, None), GetCurrentThreadId());
        let _ = AttachThreadInput(mine, theirs, true);
        // From now on Windows follows the mouse, and our window won't hear of the release.
        let _ = PostMessageW(Some(hwnd), WM_LBUTTONUP, WPARAM(0), LPARAM(((-32000i32 as u16 as isize) << 16) | (-32000i32 as u16 as isize)));
        let busy = Arc::new(Mutex::new(Busy::default()));
        let data: IDataObject = Data { offer, tell, dropped: dropped.clone(), ready: Mutex::new(None), busy: busy.clone() }.into();
        remember_button();
        let source: IDropSource = Source { dropped, stop, began: Cell::new(false) }.into();
        let mut effect = DROPEFFECT(0);
        let _ = DoDragDrop(&data, &source, DROPEFFECT_COPY, &mut effect);
        let _ = AttachThreadInput(mine, theirs, false);
        // Explorer fetches the files after that. It calls us for it, so keep answering.
        let t0 = Instant::now();
        while busy.lock().is_ok_and(|b| b.started && !b.ended) && t0.elapsed() < PATIENCE {
            let mut m = MSG::default();
            while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&m);
                DispatchMessageW(&m);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        drop(data);
        OleUninitialize();
    }
}

/// Whether the button is really held down, also for those who swapped their buttons.
fn button_down() -> bool {
    unsafe {
        let key = if GetSystemMetrics(SM_SWAPBUTTON) != 0 { VK_RBUTTON } else { VK_LBUTTON };
        GetAsyncKeyState(key.0 as i32) < 0
    }
}

/// Tell this thread that the button is down.
fn remember_button() {
    let mut keys = [0u8; 256];
    unsafe {
        if button_down() && GetKeyboardState(&mut keys).is_ok() {
            keys[VK_LBUTTON.0 as usize] |= 0x80;
            let _ = SetKeyboardState(&keys);
        }
    }
}

/// How far a program is that fetches the files in the background.
#[derive(Default)]
struct Busy {
    started: bool,
    ended: bool,
}

#[implement(IDropSource)]
struct Source {
    dropped: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    began: Cell<bool>,
}

impl IDropSource_Impl for Source_Impl {
    fn QueryContinueDrag(&self, escape: BOOL, keys: MODIFIERKEYS_FLAGS) -> HRESULT {
        if escape.as_bool() || self.stop.load(Ordering::Relaxed) {
            return DRAGDROP_S_CANCEL;
        }
        // Sharing input with another thread can make Windows forget which buttons are down.
        let down = keys.0 & MK_LBUTTON.0 != 0 || button_down();
        if down {
            self.began.set(true);
            return S_OK;
        }
        if !self.began.get() {
            return DRAGDROP_S_CANCEL;
        }
        self.dropped.store(true, Ordering::Relaxed);
        DRAGDROP_S_DROP
    }

    fn GiveFeedback(&self, _: DROPEFFECT) -> HRESULT {
        DRAGDROP_S_USEDEFAULTCURSORS
    }
}

#[implement(IDataObject, IDataObjectAsyncCapability)]
struct Data {
    offer: Offer,
    tell: Tell,
    dropped: Arc<AtomicBool>,
    /// Whether the files are there, once that's known.
    ready: Mutex<Option<bool>>,
    busy: Arc<Mutex<Busy>>,
}

fn format() -> FORMATETC {
    FORMATETC { cfFormat: CF_HDROP.0, ptd: std::ptr::null_mut(), dwAspect: DVASPECT_CONTENT.0, lindex: -1, tymed: TYMED_HGLOBAL.0 as u32 }
}

fn fits(f: *const FORMATETC) -> bool {
    // SAFETY: whoever calls this gives a format, or nothing.
    unsafe { f.as_ref() }.is_some_and(|f| f.cfFormat == CF_HDROP.0 && f.tymed & TYMED_HGLOBAL.0 as u32 != 0 && f.dwAspect == DVASPECT_CONTENT.0)
}

/// A list of files, as Windows wants it: a header, and then each path with a zero.
fn file_list(files: &[PathBuf]) -> Result<HGLOBAL> {
    let mut names: Vec<u16> = Vec::new();
    for f in files {
        names.extend(f.as_os_str().encode_wide().chain([0]));
    }
    names.push(0);
    let head = std::mem::size_of::<DROPFILES>();
    unsafe {
        let h = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, head + names.len() * 2)?;
        let p = GlobalLock(h) as *mut u8;
        if p.is_null() {
            return Err(windows::core::Error::from_thread());
        }
        (p as *mut DROPFILES).write_unaligned(DROPFILES { pFiles: head as u32, pt: POINT::default(), fNC: false.into(), fWide: true.into() });
        std::ptr::copy_nonoverlapping(names.as_ptr() as *const u8, p.add(head), names.len() * 2);
        let _ = GlobalUnlock(h);
        Ok(h)
    }
}

impl Data {
    /// Have the files downloaded, the first time that someone really wants them.
    fn fetch(&self) -> bool {
        let Ok(mut ready) = self.ready.lock() else { return false };
        *ready.get_or_insert_with(|| {
            let (tx, rx) = std::sync::mpsc::channel();
            (self.tell)(Outcome::Fetch(tx));
            rx.recv_timeout(PATIENCE).unwrap_or(false)
        })
    }
}

impl IDataObject_Impl for Data_Impl {
    fn GetData(&self, f: *const FORMATETC) -> Result<STGMEDIUM> {
        if !fits(f) {
            return Err(DV_E_FORMATETC.into());
        }
        // Before the drop some programs already want to know the names.
        if self.offer.local.is_empty() && self.dropped.load(Ordering::Relaxed) && !self.fetch() {
            return Err(DV_E_FORMATETC.into());
        }
        let h = file_list(&self.offer.files())?;
        Ok(STGMEDIUM { tymed: TYMED_HGLOBAL.0 as u32, u: STGMEDIUM_0 { hGlobal: h }, pUnkForRelease: std::mem::ManuallyDrop::new(None) })
    }

    fn GetDataHere(&self, _: *const FORMATETC, _: *mut STGMEDIUM) -> Result<()> {
        Err(DV_E_FORMATETC.into())
    }

    fn QueryGetData(&self, f: *const FORMATETC) -> HRESULT {
        if fits(f) { S_OK } else { DV_E_FORMATETC }
    }

    fn GetCanonicalFormatEtc(&self, _: *const FORMATETC, out: *mut FORMATETC) -> HRESULT {
        // SAFETY: the caller gives room for a format, or nothing.
        if let Some(o) = unsafe { out.as_mut() } {
            o.ptd = std::ptr::null_mut();
        }
        DATA_S_SAMEFORMATETC
    }

    fn SetData(&self, _: *const FORMATETC, _: *const STGMEDIUM, _: BOOL) -> Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn EnumFormatEtc(&self, direction: u32) -> Result<IEnumFORMATETC> {
        if direction != DATADIR_GET.0 as u32 {
            return Err(E_NOTIMPL.into());
        }
        unsafe { SHCreateStdEnumFmtEtc(&[format()]) }
    }

    fn DAdvise(&self, _: *const FORMATETC, _: u32, _: Ref<IAdviseSink>) -> Result<u32> {
        Err(OLE_E_ADVISENOTSUPPORTED.into())
    }

    fn DUnadvise(&self, _: u32) -> Result<()> {
        Err(OLE_E_ADVISENOTSUPPORTED.into())
    }

    fn EnumDAdvise(&self) -> Result<IEnumSTATDATA> {
        Err(OLE_E_ADVISENOTSUPPORTED.into())
    }
}

impl IDataObjectAsyncCapability_Impl for Data_Impl {
    fn SetAsyncMode(&self, _: BOOL) -> Result<()> {
        Ok(())
    }

    fn GetAsyncMode(&self) -> Result<BOOL> {
        Ok(self.offer.local.is_empty().into())
    }

    fn StartOperation(&self, _: Ref<IBindCtx>) -> Result<()> {
        if let Ok(mut b) = self.busy.lock() {
            b.started = true;
        }
        Ok(())
    }

    fn InOperation(&self) -> Result<BOOL> {
        Ok(self.busy.lock().is_ok_and(|b| b.started && !b.ended).into())
    }

    fn EndOperation(&self, _: HRESULT, _: Ref<IBindCtx>, _: u32) -> Result<()> {
        if let Ok(mut b) = self.busy.lock() {
            b.ended = true;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_of_files() {
        let h = file_list(&["C:\\a b\\ü.txt".into(), "D:\\x".into()]).unwrap();
        let drop = windows::Win32::UI::Shell::HDROP(h.0);
        let n = unsafe { windows::Win32::UI::Shell::DragQueryFileW(drop, u32::MAX, None) };
        let mut buf = [0u16; 100];
        let len = unsafe { windows::Win32::UI::Shell::DragQueryFileW(drop, 0, Some(&mut buf)) } as usize;
        assert_eq!((n, String::from_utf16_lossy(&buf[..len])), (2, "C:\\a b\\ü.txt".to_string()));
    }
}
