//! Where is the pointer during a file drag from the desktop?
//!
//! winit 0.30 reports which files are dragged over / dropped on the window, but
//! not *where*. The operating system still knows the pointer position, so we ask
//! it directly: XQueryPointer on X11 (incl. XWayland), GetCursorPos on Windows, and the
//! window itself on macOS.

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

/// The number of the main window.
#[cfg(target_os = "linux")]
pub fn window(frame: &eframe::Frame) -> Option<std::ffi::c_ulong> {
    match frame.window_handle().ok()?.as_raw() {
        RawWindowHandle::Xlib(h) => Some(h.window as std::ffi::c_ulong),
        RawWindowHandle::Xcb(h) => Some(h.window.get() as std::ffi::c_ulong),
        _ => None,
    }
}

/// Pointer position relative to the main window, in physical pixels.
#[cfg(target_os = "linux")]
pub fn pointer_pos(frame: &eframe::Frame) -> Option<(f32, f32)> {
    x11::pointer_in_window(window(frame)?)
}

#[cfg(windows)]
pub fn pointer_pos(frame: &eframe::Frame) -> Option<(f32, f32)> {
    use windows_sys::Win32::Foundation::{HWND, POINT};
    use windows_sys::Win32::Graphics::Gdi::ScreenToClient;
    use windows_sys::Win32::UI::WindowsAndMessaging::GetCursorPos;
    let hwnd = match frame.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(h) => h.hwnd.get() as HWND,
        _ => return None,
    };
    let mut p = POINT { x: 0, y: 0 };
    unsafe {
        if GetCursorPos(&mut p) == 0 || ScreenToClient(hwnd, &mut p) == 0 {
            return None;
        }
    }
    Some((p.x as f32, p.y as f32))
}

#[cfg(target_os = "macos")]
pub fn pointer_pos(frame: &eframe::Frame) -> Option<(f32, f32)> {
    let RawWindowHandle::AppKit(h) = frame.window_handle().ok()?.as_raw() else { return None };
    objc2::MainThreadMarker::new()?;
    // SAFETY: the handle has a valid view as long as the frame is there, and this is the main thread.
    let view: &objc2_app_kit::NSView = unsafe { h.ns_view.cast().as_ref() };
    let window = view.window()?;
    // Also right during a drag, when the window doesn't get events about the pointer.
    let p = view.convertPoint_fromView(window.mouseLocationOutsideOfEventStream(), None);
    let y = if view.isFlipped() { p.y } else { view.bounds().size.height - p.y };
    let scale = window.backingScaleFactor();
    Some(((p.x * scale) as f32, (y * scale) as f32))
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub fn pointer_pos(_frame: &eframe::Frame) -> Option<(f32, f32)> {
    None
}

#[cfg(target_os = "linux")]
mod x11 {
    use std::ffi::c_ulong;
    use std::sync::OnceLock;
    use x11_dl::xlib;

    struct XConn {
        lib: xlib::Xlib,
        display: *mut xlib::Display,
    }

    // The display connection is only used for read-only pointer queries.
    unsafe impl Send for XConn {}
    unsafe impl Sync for XConn {}

    fn conn() -> Option<&'static XConn> {
        static CONN: OnceLock<Option<XConn>> = OnceLock::new();
        CONN.get_or_init(|| {
            let lib = xlib::Xlib::open().ok()?;
            let display = unsafe { (lib.XOpenDisplay)(std::ptr::null()) };
            if display.is_null() {
                return None;
            }
            Some(XConn { lib, display })
        })
        .as_ref()
    }

    pub fn pointer_in_window(window: c_ulong) -> Option<(f32, f32)> {
        let c = conn()?;
        let (mut root, mut child) = (0, 0);
        let (mut rx, mut ry, mut wx, mut wy) = (0, 0, 0, 0);
        let mut mask = 0;
        let same_screen = unsafe {
            (c.lib.XQueryPointer)(c.display, window, &mut root, &mut child, &mut rx, &mut ry, &mut wx, &mut wy, &mut mask)
        };
        if same_screen == 0 {
            return None;
        }
        Some((wx as f32, wy as f32))
    }
}
