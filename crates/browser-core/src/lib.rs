//! Rust Browser core: platform-independent browser logic.
//!
//! Everything in this crate is plain Rust with no GUI or webview dependency,
//! so it is fast to compile and fully unit-testable. The `rust-browser` binary
//! crate wires it to the window and the webviews.

pub mod changelog;
pub mod crx;
pub mod feedback;
pub mod fleet;
pub mod history;
pub mod import;
pub mod instance;
pub mod linkguard;
pub mod memory;
pub mod omnibox;
pub mod placement;
pub mod popular;
pub mod prewarm;
pub mod privacy;
pub mod scriptlets;
pub mod bookmarks;
pub mod cache;
pub mod settings;
pub mod shortcuts;
pub mod tabs;
pub mod update;

pub use history::History;
pub use memory::unload_candidates;
pub use omnibox::resolve_input;
pub use settings::Settings;
pub use tabs::{Tab, TabId, TabManager};

/// Internal URL used for the built-in new-tab page.
pub const NEWTAB_URL: &str = "rustbrowser://newtab";

/// Milliseconds since the Unix epoch. Core takes timestamps as arguments
/// so the logic can be driven by a fake clock in tests.
pub fn now_ms() -> u64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Directory where Rust Browser keeps settings, session, history and the web profile.
pub fn data_dir() -> std::path::PathBuf {
    let base = dirs::data_dir().unwrap_or_else(std::env::temp_dir);
    let dir = base.join("RustBrowser");
    // The browser used to be called Kestrel: carry its profile over once
    // (tabs, history, settings, logins).
    let old = base.join("kestrel");
    if !dir.exists() && old.is_dir() {
        let _ = std::fs::rename(&old, &dir);
    }
    dir
}

/// Write `contents` to `path` atomically (write temp file, then rename),
/// so a crash mid-write never leaves a corrupt settings or session file.
pub fn write_atomic(path: &std::path::Path, contents: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, contents)?;
    std::fs::rename(tmp, path)
}
