// Gives the Windows .exe its icon and file details. Does nothing on other platforms.
fn main() {
    println!("cargo:rerun-if-changed=assets/icons/cybertux.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/icons/cybertux.ico");
        res.set("ProductName", "CyberTux");
        res.set("FileDescription", "CyberTux file transfer client");
        res.set("CompanyName", "Triwarr");
        res.set("LegalCopyright", "Copyright (c) 2026 Triwar Design. GNU GPL v3 or later.");
        if let Err(e) = res.compile() {
            println!("cargo:warning=could not embed the Windows icon: {e}");
        }
    }
}
