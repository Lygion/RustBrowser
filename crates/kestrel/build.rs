// Embeds the app icon and version info into kestrel.exe when targeting
// Windows (works natively with MSVC and when cross-compiling with mingw).
fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/icon.ico");
        res.set("ProductName", "Kestrel");
        res.set("FileDescription", "Kestrel browser");
        res.compile().expect("failed to embed Windows resources");
    }
}
