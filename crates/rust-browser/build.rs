// Embeds the app icon and version info into RustBrowser.exe when targeting
// Windows (works natively with MSVC and when cross-compiling with mingw).
fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/icon.ico");
        res.set("ProductName", "Rust Browser");
        res.set("FileDescription", "Rust Browser");
        res.set("CompanyName", "Lygion");
        res.set("LegalCopyright", "Lygion");
        res.compile().expect("failed to embed Windows resources");
    }
}
