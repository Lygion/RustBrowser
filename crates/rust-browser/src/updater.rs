//! Self-update from GitHub Releases.
//!
//! On start (and from Ctrl+K → "Check for updates") Rust Browser asks GitHub for
//! the latest *published* release of its repo. If it is newer than this build
//! and carries `RustBrowser.exe` with a SHA-256 (GitHub's asset digest or a
//! `RustBrowser.exe.sha256` file), the toolbar offers "Update to vX". Installing:
//! download next to the running exe, verify the hash, rename the running exe
//! to `RustBrowser.exe.old` (Windows allows renaming a running exe), move the new
//! one into place and restart. The `.old` file is deleted on the next start.
//! Downloads use the OS's built-in `curl`, like the filter-list updater.

use browser_core::update::{self, Available};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

/// GitHub repo to update from, "owner/name". Set at build time with
/// `RUSTBROWSER_UPDATE_REPO=owner/RustBrowser`; settings can override it.
pub const DEFAULT_REPO: &str = match option_env!("RUSTBROWSER_UPDATE_REPO") {
    Some(r) => r,
    None => "",
};

pub const CURRENT: &str = env!("CARGO_PKG_VERSION");

/// Remove what a previous update left behind.
pub fn cleanup(exe: &Path) {
    let _ = std::fs::remove_file(exe.with_extension("exe.old"));
    let _ = std::fs::remove_file(exe.with_extension("old"));
    let _ = std::fs::remove_file(exe.with_extension("download"));
}

/// Ask GitHub for the latest release. Blocking; call from a thread.
pub fn check(repo: &str) -> Result<Option<Available>, String> {
    if repo.is_empty() || !repo.contains('/') {
        return Err("no update repository configured".into());
    }
    let url = format!("https://api.github.com/repos/{repo}/releases/latest");
    let body = fetch_text(&url).ok_or("could not reach GitHub")?;
    if body.contains("\"Not Found\"") {
        return Ok(None); // no published release yet
    }
    let mut found = update::pick_update(&body, CURRENT, update::WINDOWS_ASSET);
    // Show every version's notes between this one and the new one (not just
    // the newest), from the CHANGELOG.md attached to the release.
    if let Some(a) = found.as_mut() {
        let url = format!("https://github.com/{repo}/releases/download/v{}/CHANGELOG.md", a.version);
        if let Some(md) = fetch_text(&url) {
            let range = browser_core::changelog::between(&md, CURRENT, &a.version);
            if !range.is_empty() {
                a.notes = range;
            }
        }
    }
    Ok(found)
}

/// Download, verify and swap in the new exe. Blocking; call from a thread.
/// On success the running exe has been replaced and the caller restarts.
pub fn install(a: &Available, exe: &Path) -> Result<(), String> {
    let expected = match &a.sha256 {
        Some(h) => h.clone(),
        None => {
            let url = a.sha256_url.as_deref().ok_or("release has no checksum")?;
            let text = fetch_text(url).ok_or("could not download the checksum")?;
            update::parse_sha256_file(&text).ok_or("checksum file is not valid")?
        }
    };
    let tmp = exe.with_extension("download");
    if !crate::filters::download(&a.url, &tmp) {
        return Err("download failed".into());
    }
    let bytes = std::fs::read(&tmp).map_err(|e| e.to_string())?;
    let got: String = Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect();
    if got != expected {
        let _ = std::fs::remove_file(&tmp);
        return Err("checksum mismatch: the download was not installed".into());
    }
    let old = exe.with_extension("exe.old");
    let _ = std::fs::remove_file(&old);
    std::fs::rename(exe, &old).map_err(|e| format!("could not move the old version aside: {e}"))?;
    if let Err(e) = std::fs::rename(&tmp, exe) {
        let _ = std::fs::rename(&old, exe); // put the old one back
        return Err(format!("could not install: {e}"));
    }
    Ok(())
}

/// The installer's id (see installer/RustBrowser.iss). Windows lists the
/// installed app under this key in Settings > Apps.
const INSTALLER_APP_ID: &str = "{B798F12C-D30D-45E4-8F1E-A710F0FFB563}";

/// After a self-update, keep the version shown in Settings > Apps in step
/// with the running exe. Only for installed copies (the installer leaves
/// `unins000.exe` next to the exe); a portable exe is left alone. Called once
/// per new version, so the `reg` process costs nothing day to day.
pub fn sync_installed_version(exe: &Path) {
    let Some(dir) = exe.parent() else { return };
    if !dir.join("unins000.exe").exists() {
        return;
    }
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let key = format!(r"HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\{INSTALLER_APP_ID}_is1");
    for (name, value) in [("DisplayVersion", CURRENT.to_string()), ("DisplayName", "Rust Browser".to_string())] {
        let _ = std::process::Command::new("reg")
            .args(["add", &key, "/v", name, "/t", "REG_SZ", "/d", &value, "/f"])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();
    }
}

fn fetch_text(url: &str) -> Option<String> {
    let dir = std::env::temp_dir();
    let tmp: PathBuf = dir.join(format!("rustbrowser-update-{}.tmp", std::process::id()));
    let ok = crate::filters::download(url, &tmp);
    let text = ok.then(|| std::fs::read_to_string(&tmp).ok()).flatten();
    let _ = std::fs::remove_file(&tmp);
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup(tag: &str) -> (PathBuf, PathBuf, String) {
        let d = std::env::temp_dir().join(format!("rustbrowser-upd-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("app")).unwrap();
        let exe = d.join("app/RustBrowser.exe");
        std::fs::write(&exe, b"old build").unwrap();
        let new = d.join("rustbrowser-new.exe");
        std::fs::write(&new, b"new build").unwrap();
        let hash: String = Sha256::digest(b"new build").iter().map(|b| format!("{b:02x}")).collect();
        (exe, new, hash)
    }

    #[test]
    fn installs_verified_update_and_cleans_up() {
        let (exe, new, hash) = setup("ok");
        let a = Available {
            version: "9.9.9".into(),
            url: format!("file://{}", new.display()),
            sha256_url: None,
            sha256: Some(hash),
            notes: String::new(),
        };
        install(&a, &exe).unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), b"new build");
        assert_eq!(std::fs::read(exe.with_extension("exe.old")).unwrap(), b"old build");
        cleanup(&exe);
        assert!(!exe.with_extension("exe.old").exists());
    }

    #[test]
    fn refuses_tampered_download() {
        let (exe, new, _) = setup("bad");
        let a = Available {
            version: "9.9.9".into(),
            url: format!("file://{}", new.display()),
            sha256_url: None,
            sha256: Some("0".repeat(64)),
            notes: String::new(),
        };
        assert!(install(&a, &exe).unwrap_err().contains("checksum"));
        assert_eq!(std::fs::read(&exe).unwrap(), b"old build");
        assert!(!exe.with_extension("download").exists());
    }

    #[test]
    fn uses_sha256_file_when_no_digest() {
        let (exe, new, hash) = setup("file");
        let sha = new.with_extension("exe.sha256");
        std::fs::write(&sha, format!("{hash}  RustBrowser.exe\n")).unwrap();
        let a = Available {
            version: "9.9.9".into(),
            url: format!("file://{}", new.display()),
            sha256_url: Some(format!("file://{}", sha.display())),
            sha256: None,
            notes: String::new(),
        };
        install(&a, &exe).unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), b"new build");
    }
}
