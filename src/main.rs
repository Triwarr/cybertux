// No console window behind the app on Windows (release builds).
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
// Without the datacenter some of what it uses is left over.
#![cfg_attr(not(feature = "datacenter"), allow(dead_code))]

mod app;
mod cert;
mod claims;
mod clock;
mod cloud;
mod copy;
mod dnd;
mod download;
mod dragout;
mod edgetest;
mod files;
mod ftp;
mod ftp_conn;
mod ftp_list;
mod icon;
mod icons;
mod import;
mod known_hosts;
mod limits;
#[cfg(target_os = "macos")]
mod mac;
mod mime;
mod model;
mod moved;
mod names;
mod net;
mod objects;
mod remote;
mod resume;
mod schedule;
mod selftest;
mod sftp;
mod signing;
mod ssh;
mod ssh_config;
mod store;
mod sync;
mod transfers;
mod unfinished;
mod update;
mod upload;
mod webdav;

fn window_icon() -> egui::IconData {
    // The one in the app bundle is sharper, and follows the user's icon style.
    #[cfg(target_os = "macos")]
    if mac::bundle().is_some() {
        return egui::IconData::default();
    }
    icon::icon_data()
}

fn main() -> eframe::Result<()> {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .worker_threads(4)
        .build()
        .expect("tokio runtime");

    // Before anything can replace the program's file.
    update::program();
    let args: Vec<String> = std::env::args().collect();
    #[cfg(windows)]
    if args.len() > 1 {
        // Command-line modes (--selftest, --version, …) print text: attach to the
        // terminal that started us, since the release .exe has no console of its own.
        unsafe {
            windows_sys::Win32::System::Console::AttachConsole(windows_sys::Win32::System::Console::ATTACH_PARENT_PROCESS);
        }
    }
    if args.get(1).map(|a| a == "--version" || a == "-V").unwrap_or(false) {
        println!("CyberTux {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    if args.get(1).map(|a| a == "--help" || a == "-h").unwrap_or(false) {
        println!("CyberTux {}: file transfers over SFTP, FTP, WebDAV and cloud storage\n", env!("CARGO_PKG_VERSION"));
        println!("Usage: cybertux [address]        for example: cybertux sftp://me@example.com/var/www");
        println!("       cybertux --sync           carry out the scheduled synchronizations whose time it is");
        println!("       cybertux --sync --all     all of them, now. With --dry-run it only tells what would change");
        println!("       cybertux --update         get the latest version");
        println!("       cybertux --version");
        return Ok(());
    }
    if args.get(1).map(|a| a == "--update").unwrap_or(false) {
        update::clean();
        match rt.block_on(update::in_terminal()) {
            Ok(()) => {
                update::start_next();
                std::process::exit(0)
            }
            Err(e) => {
                eprintln!("CyberTux: {}", net::plain(&e));
                std::process::exit(1);
            }
        }
    }
    if let Some(cmd @ ("--new-update-key" | "--sign-update")) = args.get(1).map(String::as_str) {
        let r = match (cmd, args.get(2), args.get(3)) {
            ("--new-update-key", Some(f), _) => signing::make(f),
            ("--sign-update", Some(v), Some(f)) => signing::sign_file(v, f),
            _ => Err(anyhow::anyhow!("Usage: --new-update-key FILE, or --sign-update VERSION SHA256SUMS.txt")),
        };
        if let Err(e) = r {
            eprintln!("CyberTux: {e:#}");
            std::process::exit(1);
        }
        std::process::exit(0);
    }
    if args.get(1).map(|a| a == "--sync").unwrap_or(false) {
        let has = |w: &str| args.iter().skip(2).any(|a| a == w);
        match rt.block_on(schedule::in_terminal(has("--all"), has("--dry-run"))) {
            Ok(good) => std::process::exit(if good { 0 } else { 1 }),
            Err(e) => {
                eprintln!("CyberTux: {}", net::plain(&e));
                std::process::exit(1);
            }
        }
    }
    if args.get(1).map(|a| a == "--edgetest").unwrap_or(false) {
        let url = args.get(2).cloned().unwrap_or_default();
        let secret = args.get(3).cloned().filter(|s| !s.is_empty());
        let dir = args.get(4).cloned().unwrap_or_default();
        match rt.block_on(edgetest::run(&url, secret, &dir)) {
            Ok(()) => std::process::exit(0),
            Err(e) => {
                eprintln!("EDGETEST FAILED: {e:#}");
                std::process::exit(1);
            }
        }
    }
    if args.get(1).map(|a| a == "--selftest").unwrap_or(false) {
        let url = args.get(2).cloned().unwrap_or_default();
        let secret = args.get(3).cloned().filter(|s| !s.is_empty());
        let extra: Vec<(String, String)> = args.iter().skip(4).filter_map(|a| a.split_once('=').map(|(k, v)| (k.to_string(), v.to_string()))).collect();
        match rt.block_on(selftest::run(&url, secret, &extra)) {
            Ok(()) => std::process::exit(0),
            Err(e) => {
                eprintln!("SELFTEST FAILED: {e:#}");
                std::process::exit(1);
            }
        }
    }

    // `cybertux sftp://me@host/folder`
    let open = args.get(1).filter(|a| a.contains("://")).cloned();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("CyberTux")
            .with_app_id("io.cybertux.CyberTux")
            .with_inner_size([1000.0, 640.0])
            .with_min_inner_size([640.0, 400.0])
            .with_icon(std::sync::Arc::new(window_icon())),
        // winit 0.30 has no file drag-and-drop on native Wayland, so run through
        // XWayland, where dropping from Nemo/Dolphin/Nautilus works everywhere.
        // Native Wayland is used when there's no XWayland (no DISPLAY), or with CYBERTUX_WAYLAND=1.
        #[cfg(target_os = "linux")]
        event_loop_builder: if std::env::var_os("CYBERTUX_WAYLAND").is_some() || std::env::var_os("DISPLAY").is_none() {
            None
        } else {
            Some(Box::new(|b| {
                use winit::platform::x11::EventLoopBuilderExtX11;
                b.with_x11();
            }))
        },
        // Our own menu comes later (see mac.rs).
        #[cfg(target_os = "macos")]
        event_loop_builder: Some(Box::new(|b| {
            use winit::platform::macos::EventLoopBuilderExtMacOS;
            b.with_default_menu(false);
        })),
        // Window size/position: in the portable data folder when running portable.
        persistence_path: store::portable_dir().map(|d| d.join("config").join("window.ron")),
        ..Default::default()
    };
    #[cfg(target_os = "macos")]
    mac::before_start();
    let handle = rt.handle().clone();
    let res = eframe::run_native(
        "CyberTux",
        options,
        Box::new(move |cc| Ok(Box::new(app::CyberTuxApp::new(cc, handle, open)))),
    );
    // The main window is gone: end the process now. Don't wait for background work
    // (open connections, file dialogs, worker threads) that could keep it alive
    // with no window left to close it.
    app::dbg_log("event loop finished");
    // The window is gone. Let stopped transfers finish deleting their partial files.
    let t0 = std::time::Instant::now();
    while transfers::RUNNING.load(std::sync::atomic::Ordering::SeqCst) > 0 && t0.elapsed() < std::time::Duration::from_secs(3) {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    app::dbg_log("transfers cleaned up");
    rt.shutdown_timeout(std::time::Duration::from_millis(300));
    resume::leave();
    if res.is_ok() {
        update::start_next();
    }
    app::dbg_log("exiting");
    if let Err(e) = res {
        eprintln!("CyberTux: {e}");
        rfd::MessageDialog::new()
            .set_level(rfd::MessageLevel::Error)
            .set_title("CyberTux")
            .set_description(format!("CyberTux could not open its window. It needs a graphics driver with OpenGL 2 or newer.\n\n{e}"))
            .show();
        std::process::exit(1);
    }
    std::process::exit(0)
}
