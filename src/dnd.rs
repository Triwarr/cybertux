//! Where is the pointer during a file drag from the desktop?
//!
//! winit 0.30 reports which files are dragged over / dropped on the window, but
//! not *where*. During an X11 drag-and-drop the X server still knows the pointer
//! position, so we ask it directly with XQueryPointer.

use raw_window_handle::{HasWindowHandle, RawWindowHandle};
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

/// The X11 window id of the main window, if it runs on X11 / XWayland.
pub fn x11_window(frame: &eframe::Frame) -> Option<c_ulong> {
    match frame.window_handle().ok()?.as_raw() {
        RawWindowHandle::Xlib(h) => Some(h.window as c_ulong),
        RawWindowHandle::Xcb(h) => Some(h.window.get() as c_ulong),
        _ => None,
    }
}

/// Pointer position relative to `window`, in physical pixels.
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
