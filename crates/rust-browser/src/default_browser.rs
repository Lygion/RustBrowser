//! Default browser support.
//!
//! Windows only lets the user pick the default browser, in Settings > Apps >
//! Default apps. What an app can do is register itself so it is offered
//! there, then open that page for the user. Registration is per user (HKCU),
//! so it needs no admin rights, and is refreshed at every start so it follows
//! the program if it moves. The installer removes it on uninstall.

use std::path::Path;
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegGetValueW, RegSetKeyValueW,
};
use windows_core::{HSTRING, PCWSTR};

const CLIENT: &str = r"Software\Clients\StartMenuInternet\RustBrowser";
pub const URL_PROGID: &str = "RustBrowserURL";
const HTML_PROGID: &str = "RustBrowserHTML";
/// The name Windows shows in Default apps.
pub const APP_NAME: &str = "Rust Browser";

fn set(key: &str, name: &str, value: &str) -> bool {
    let data: Vec<u16> = value.encode_utf16().chain(Some(0)).collect();
    let name = HSTRING::from(name);
    let name = if name.is_empty() { PCWSTR::null() } else { PCWSTR(name.as_ptr()) };
    unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            &HSTRING::from(key),
            name,
            REG_SZ.0,
            Some(data.as_ptr().cast()),
            (data.len() * 2) as u32,
        ) == ERROR_SUCCESS
    }
}

fn get(root: HKEY, key: &str, name: &str) -> Option<String> {
    let mut buf = [0u16; 512];
    let mut len = (buf.len() * 2) as u32;
    let ok = unsafe {
        RegGetValueW(
            root,
            &HSTRING::from(key),
            &HSTRING::from(name),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut len),
        ) == ERROR_SUCCESS
    };
    ok.then(|| {
        let n = (len as usize / 2).saturating_sub(1).min(buf.len());
        String::from_utf16_lossy(&buf[..n])
    })
}

/// Offer Rust Browser for web links and web files in Default apps.
pub fn register(exe: &Path) -> bool {
    let exe = exe.display().to_string();
    let icon = format!("{exe},0");
    let open = format!("\"{exe}\" \"%1\"");
    let caps = format!(r"{CLIENT}\Capabilities");
    let mut ok = true;
    let mut put = |k: &str, n: &str, v: &str| ok &= set(k, n, v);

    put(CLIENT, "", APP_NAME);
    put(&format!(r"{CLIENT}\DefaultIcon"), "", &icon);
    put(&format!(r"{CLIENT}\shell\open\command"), "", &format!("\"{exe}\""));
    put(&caps, "ApplicationName", APP_NAME);
    put(&caps, "ApplicationDescription", "A lean, fast browser by Lygion");
    put(&caps, "ApplicationIcon", &icon);
    put(&format!(r"{caps}\StartMenu"), "StartMenuInternet", "RustBrowser");
    for scheme in ["http", "https"] {
        put(&format!(r"{caps}\URLAssociations"), scheme, URL_PROGID);
    }
    for ext in [".htm", ".html", ".shtml", ".xht", ".xhtml", ".svg", ".pdf"] {
        put(&format!(r"{caps}\FileAssociations"), ext, HTML_PROGID);
    }
    for (progid, what) in [(URL_PROGID, "Rust Browser URL"), (HTML_PROGID, "Rust Browser Document")] {
        let k = format!(r"Software\Classes\{progid}");
        put(&k, "", what);
        put(&k, "FriendlyTypeName", what);
        if progid == URL_PROGID {
            put(&k, "URL Protocol", "");
        }
        put(&format!(r"{k}\Application"), "ApplicationName", APP_NAME);
        put(&format!(r"{k}\Application"), "ApplicationIcon", &icon);
        put(&format!(r"{k}\DefaultIcon"), "", &icon);
        put(&format!(r"{k}\shell\open\command"), "", &open);
    }
    put(r"Software\RegisteredApplications", APP_NAME, &caps);
    ok
}

/// Whether web links currently open in Rust Browser.
pub fn is_default() -> bool {
    let key = r"Software\Microsoft\Windows\Shell\Associations\UrlAssociations\https\UserChoice";
    get(HKEY_CURRENT_USER, key, "ProgId").is_some_and(|p| p == URL_PROGID)
}

/// Open Default apps on Rust Browser's page, where the user confirms.
/// (Through the shell, like Chrome does: explorer.exe doesn't understand
/// the address and opens Documents instead.)
pub fn open_settings() {
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let url = HSTRING::from("ms-settings:defaultapps?registeredAppUser=Rust%20Browser");
    let r = unsafe { ShellExecuteW(None, &HSTRING::from("open"), &url, PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL) };
    if (r.0 as isize) <= 32 {
        // Older Windows: the general Default apps page.
        let url = HSTRING::from("ms-settings:defaultapps");
        unsafe {
            ShellExecuteW(None, &HSTRING::from("open"), &url, PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL);
        }
    }
}

/// At startup: keep an existing registration pointing at this program, and
/// register installed copies (a portable copy registers only when the user
/// asks for it).
pub fn refresh(exe: &Path) {
    let installed = exe.parent().is_some_and(|d| d.join("unins000.exe").exists());
    let registered = get(HKEY_CURRENT_USER, CLIENT, "").is_some();
    if installed || registered {
        register(exe);
    }
}
