//! Bitwarden password manager.
//!
//! Rust Browser runs the official Bitwarden extension inside the engine
//! (WebView2 browser extensions). On first run it downloads Bitwarden's
//! package from the Chrome Web Store (Edge Add-ons as a fallback), unpacks
//! it next to the browser's data and adds it to the profile. Bitwarden then
//! works as it does in Chrome or Edge: its autofill menu in login fields,
//! "save this login?" prompts, and its own pop-up (opened from the toolbar)
//! for the vault, generator and settings. Your vault stays with Bitwarden;
//! Rust Browser never sees it.

use std::path::{Path, PathBuf};

const CHROME_ID: &str = "nngceckbapebfimnlniiiahkandclblb";
const EDGE_ID: &str = "jbkfoedolllekgbhcbcoahefnbanhhlh";

/// Size of the pop-up, like Bitwarden's pop-up in Chrome.
pub const POPUP_W: f64 = 380.0;
pub const POPUP_H: f64 = 600.0;

/// Where the unpacked extension lives (outside the engine profile, so
/// clearing site data doesn't delete it).
pub fn dir(data: &Path) -> PathBuf {
    data.join("extensions").join("bitwarden")
}

pub fn installed(dir: &Path) -> bool {
    dir.join("manifest.json").is_file()
}

/// Download and unpack the latest Bitwarden into `dir` (blocking).
pub fn download(dir: &Path) -> Result<(), String> {
    let parent = dir.parent().ok_or("bad folder")?;
    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let crx = parent.join("bitwarden.crx");
    let urls = [
        format!(
            "https://clients2.google.com/service/update2/crx?response=redirect&prodversion=140.0.0.0&acceptformat=crx2,crx3&x=id%3D{CHROME_ID}%26uc"
        ),
        format!(
            "https://edge.microsoft.com/extensionwebstorebase/v1/crx?response=redirect&prod=chromiumcrx&prodchannel=&x=id%3D{EDGE_ID}%26installsource%3Dondemand%26uc"
        ),
    ];
    let mut last = String::from("download failed");
    for url in &urls {
        let _ = std::fs::remove_file(&crx);
        if !crate::filters::download(url, &crx) {
            continue;
        }
        match unpack(&crx, dir) {
            Ok(()) => {
                let _ = std::fs::remove_file(&crx);
                return Ok(());
            }
            Err(e) => last = e,
        }
    }
    let _ = std::fs::remove_file(&crx);
    Err(last)
}

fn unpack(crx: &Path, dir: &Path) -> Result<(), String> {
    let bytes = std::fs::read(crx).map_err(|e| e.to_string())?;
    let zip = browser_core::crx::zip_payload(&bytes).ok_or("not an extension package")?;
    let parent = dir.parent().ok_or("bad folder")?;
    let zip_path = parent.join("bitwarden.zip");
    let tmp = parent.join("bitwarden.new");
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
    std::fs::write(&zip_path, zip).map_err(|e| e.to_string())?;
    // Windows' built-in tar (bsdtar) reads zip files.
    let mut cmd = std::process::Command::new("tar");
    cmd.arg("-xf").arg(&zip_path).arg("-C").arg(&tmp);
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let ok = cmd.status().map(|s| s.success()).unwrap_or(false);
    let _ = std::fs::remove_file(&zip_path);
    if !ok || !tmp.join("manifest.json").is_file() {
        let _ = std::fs::remove_dir_all(&tmp);
        return Err("could not unpack Bitwarden".into());
    }
    // Store signatures; unpacked extensions may not contain "_" folders.
    let _ = std::fs::remove_dir_all(tmp.join("_metadata"));
    let _ = std::fs::remove_dir_all(dir);
    std::fs::rename(&tmp, dir).map_err(|e| e.to_string())
}

/// Bitwarden's version, from its manifest.
pub fn version(dir: &Path) -> String {
    manifest(dir)["version"].as_str().unwrap_or("").to_string()
}

/// The pop-up page, relative to the extension root.
pub fn popup_page(dir: &Path) -> String {
    let m = manifest(dir);
    m["action"]["default_popup"]
        .as_str()
        .or(m["browser_action"]["default_popup"].as_str())
        .unwrap_or("popup/index.html")
        .trim_start_matches('/')
        .to_string()
}

fn manifest(dir: &Path) -> serde_json::Value {
    std::fs::read(dir.join("manifest.json"))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

/// Add the unpacked extension to the engine profile `wv` uses. `done` gets
/// the extension's id (or an error).
pub fn register(wv: &wry::WebView, dir: &Path, done: impl FnOnce(Result<String, String>) + 'static) {
    use webview2_com::Microsoft::Web::WebView2::Win32::*;
    use webview2_com::{ProfileAddBrowserExtensionCompletedHandler, take_pwstr};
    use windows::core::{HSTRING, Interface, PWSTR};
    use wry::WebViewExtWindows;

    let profile = unsafe {
        wv.webview()
            .cast::<ICoreWebView2_13>()
            .and_then(|c| c.Profile())
            .and_then(|p| p.cast::<ICoreWebView2Profile7>())
    };
    let profile = match profile {
        Ok(p) => p,
        Err(_) => {
            done(Err("this WebView2 version has no extension support; update Microsoft Edge WebView2".into()));
            return;
        }
    };
    let done = std::cell::RefCell::new(Some(done));
    let done = std::rc::Rc::new(done);
    let d2 = done.clone();
    let handler = ProfileAddBrowserExtensionCompletedHandler::create(Box::new(move |res, ext| {
        let out = match (res, ext) {
            (Ok(()), Some(ext)) => {
                let mut p = PWSTR::null();
                unsafe { ext.Id(&mut p) }
                    .map(|_| take_pwstr(p))
                    .map_err(|e| e.to_string())
            }
            (Err(e), _) => Err(e.to_string()),
            _ => Err("no extension".into()),
        };
        if let Some(f) = d2.borrow_mut().take() {
            f(out);
        }
        Ok(())
    }));
    let r = unsafe { profile.AddBrowserExtension(&HSTRING::from(dir), &handler) };
    if let Err(e) = r
        && let Some(f) = done.borrow_mut().take()
    {
        f(Err(e.to_string()));
    }
}

/// Call `f` when the page asks to close its window (Bitwarden closes its
/// pop-up after filling a login).
pub fn on_close_requested(wv: &wry::WebView, f: impl Fn() + 'static) {
    use webview2_com::WindowCloseRequestedEventHandler;
    use wry::WebViewExtWindows;
    let mut token = Default::default();
    unsafe {
        let _ = wv.webview().add_WindowCloseRequested(
            &WindowCloseRequestedEventHandler::create(Box::new(move |_, _| {
                f();
                Ok(())
            })),
            &mut token,
        );
    }
}
