//! Site permissions (camera, microphone, location, notifications...).
//!
//! The engine asks us when a site wants one. A decision already saved for
//! the site is applied by the engine itself; otherwise the request is held
//! (a deferral) and the main loop shows our own Allow / Block prompt.
//! Allow and Block are saved in the browser profile, so the engine
//! remembers them; dismissing the prompt blocks this once without saving.
//! The site panel and the Options page read and change the saved decisions
//! through the profile, so there is one place they are kept.

use std::cell::RefCell;
use std::collections::HashMap;
use webview2_com::Microsoft::Web::WebView2::Win32::*;

/// (id, label, icon) for each permission we show, in display order.
pub const KINDS: &[(&str, &str, &str)] = &[
    ("camera", "Camera", "\u{1F4F7}"),
    ("microphone", "Microphone", "\u{1F3A4}"),
    ("location", "Location", "\u{1F4CD}"),
    ("notifications", "Notifications", "\u{1F514}"),
    ("clipboard", "Read clipboard", "\u{1F4CB}"),
    ("downloads", "Auto downloads", "\u{2B07}"),
    ("sensors", "Motion sensors", "\u{1F9ED}"),
    ("midi", "MIDI devices", "\u{1F3B9}"),
    ("windows", "Window placement", "\u{1F5D4}"),
    ("fonts", "Local fonts", "\u{1F524}"),
    ("files", "Edit files", "\u{1F4C1}"),
];

/// The six shown for every site; the rest only when changed.
pub const MAIN: usize = 6;

fn kind_id(k: COREWEBVIEW2_PERMISSION_KIND) -> Option<&'static str> {
    Some(match k {
        COREWEBVIEW2_PERMISSION_KIND_CAMERA => "camera",
        COREWEBVIEW2_PERMISSION_KIND_MICROPHONE => "microphone",
        COREWEBVIEW2_PERMISSION_KIND_GEOLOCATION => "location",
        COREWEBVIEW2_PERMISSION_KIND_NOTIFICATIONS => "notifications",
        COREWEBVIEW2_PERMISSION_KIND_CLIPBOARD_READ => "clipboard",
        COREWEBVIEW2_PERMISSION_KIND_MULTIPLE_AUTOMATIC_DOWNLOADS => "downloads",
        COREWEBVIEW2_PERMISSION_KIND_OTHER_SENSORS => "sensors",
        COREWEBVIEW2_PERMISSION_KIND_MIDI_SYSTEM_EXCLUSIVE_MESSAGES => "midi",
        COREWEBVIEW2_PERMISSION_KIND_WINDOW_MANAGEMENT => "windows",
        COREWEBVIEW2_PERMISSION_KIND_LOCAL_FONTS => "fonts",
        COREWEBVIEW2_PERMISSION_KIND_FILE_READ_WRITE => "files",
        _ => return None,
    })
}

fn kind_of(id: &str) -> Option<COREWEBVIEW2_PERMISSION_KIND> {
    Some(match id {
        "camera" => COREWEBVIEW2_PERMISSION_KIND_CAMERA,
        "microphone" => COREWEBVIEW2_PERMISSION_KIND_MICROPHONE,
        "location" => COREWEBVIEW2_PERMISSION_KIND_GEOLOCATION,
        "notifications" => COREWEBVIEW2_PERMISSION_KIND_NOTIFICATIONS,
        "clipboard" => COREWEBVIEW2_PERMISSION_KIND_CLIPBOARD_READ,
        "downloads" => COREWEBVIEW2_PERMISSION_KIND_MULTIPLE_AUTOMATIC_DOWNLOADS,
        "sensors" => COREWEBVIEW2_PERMISSION_KIND_OTHER_SENSORS,
        "midi" => COREWEBVIEW2_PERMISSION_KIND_MIDI_SYSTEM_EXCLUSIVE_MESSAGES,
        "windows" => COREWEBVIEW2_PERMISSION_KIND_WINDOW_MANAGEMENT,
        "fonts" => COREWEBVIEW2_PERMISSION_KIND_LOCAL_FONTS,
        "files" => COREWEBVIEW2_PERMISSION_KIND_FILE_READ_WRITE,
        _ => return None,
    })
}

pub fn label(id: &str) -> &'static str {
    KINDS.iter().find(|k| k.0 == id).map(|k| k.1).unwrap_or("Something else")
}

/// `https://meet.google.com` from any address on that site.
pub fn origin_of(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    if !matches!(scheme, "http" | "https") {
        return None;
    }
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = host.rsplit('@').next().unwrap_or(host);
    if host.is_empty() {
        return None;
    }
    Some(format!("{scheme}://{}", host.to_ascii_lowercase()))
}

/// A site asking for a permission, waiting for an answer.
#[derive(Debug, Clone)]
pub struct Request {
    pub key: u64,
    pub origin: String,
    pub kind: &'static str,
}

type Held = (ICoreWebView2PermissionRequestedEventArgs, ICoreWebView2Deferral);

thread_local! {
    static PENDING: RefCell<HashMap<u64, Held>> = RefCell::new(HashMap::new());
    static NEXT: std::cell::Cell<u64> = const { std::cell::Cell::new(1) };
}

/// Watch a tab's permission requests.
pub fn hook(wv: &wry::WebView, send: impl Fn(Request) + 'static) {
    use webview2_com::{PermissionRequestedEventHandler, take_pwstr};
    use windows::core::{Interface, PWSTR};
    use wry::WebViewExtWindows;
    let core = wv.webview();
    let mut token = Default::default();
    let _ = unsafe {
        core.add_PermissionRequested(
            &PermissionRequestedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                // Already decided for this site: the engine applies it.
                let mut state = COREWEBVIEW2_PERMISSION_STATE_DEFAULT;
                args.State(&mut state)?;
                if state != COREWEBVIEW2_PERMISSION_STATE_DEFAULT {
                    return Ok(());
                }
                let mut k = COREWEBVIEW2_PERMISSION_KIND_UNKNOWN_PERMISSION;
                args.PermissionKind(&mut k)?;
                let Some(kind) = kind_id(k) else { return Ok(()) };
                let mut p = PWSTR::null();
                args.Uri(&mut p)?;
                let Some(origin) = origin_of(&take_pwstr(p)) else {
                    args.SetState(COREWEBVIEW2_PERMISSION_STATE_DENY)?;
                    return Ok(());
                };
                // Our prompt replaces the engine's.
                if let Ok(a2) = args.cast::<ICoreWebView2PermissionRequestedEventArgs2>() {
                    let _ = a2.SetHandled(true);
                }
                let key = NEXT.with(|n| {
                    let k = n.get();
                    n.set(k + 1);
                    k
                });
                let deferral = args.GetDeferral()?;
                PENDING.with(|m| m.borrow_mut().insert(key, (args.clone(), deferral)));
                send(Request { key, origin, kind });
                Ok(())
            })),
            &mut token,
        )
    };
}

/// Answer a request: Some(true) allow, Some(false) block (both remembered),
/// None to block just this once (the prompt was dismissed).
pub fn answer(key: u64, allow: Option<bool>) {
    let Some((args, deferral)) = PENDING.with(|m| m.borrow_mut().remove(&key)) else { return };
    unsafe {
        use windows::core::Interface;
        let state = if allow == Some(true) {
            COREWEBVIEW2_PERMISSION_STATE_ALLOW
        } else {
            COREWEBVIEW2_PERMISSION_STATE_DENY
        };
        if allow.is_none()
            && let Ok(a3) = args.cast::<ICoreWebView2PermissionRequestedEventArgs3>()
        {
            let _ = a3.SetSavesInProfile(false);
        }
        let _ = args.SetState(state);
        let _ = deferral.Complete();
    }
}

fn profile(wv: &wry::WebView) -> Option<ICoreWebView2Profile4> {
    use windows::core::Interface;
    use wry::WebViewExtWindows;
    unsafe {
        wv.webview()
            .cast::<ICoreWebView2_13>()
            .and_then(|c| c.Profile())
            .and_then(|p| p.cast::<ICoreWebView2Profile4>())
            .ok()
    }
}

/// One saved decision: (origin, kind id, "allow" | "block").
pub type Saved = (String, &'static str, &'static str);

/// Every saved decision, sorted by site.
pub fn list(wv: &wry::WebView, done: impl FnOnce(Vec<Saved>) + 'static) {
    use webview2_com::{GetNonDefaultPermissionSettingsCompletedHandler, take_pwstr};
    use windows::core::PWSTR;
    let Some(p) = profile(wv) else {
        done(Vec::new());
        return;
    };
    let done = std::rc::Rc::new(RefCell::new(Some(done)));
    let d2 = done.clone();
    let h = GetNonDefaultPermissionSettingsCompletedHandler::create(Box::new(move |_, view| {
        let mut out = Vec::new();
        if let Some(view) = view {
            let mut n = 0u32;
            unsafe {
                let _ = view.Count(&mut n);
                for i in 0..n {
                    let Ok(s) = view.GetValueAtIndex(i) else { continue };
                    let (mut k, mut st, mut o) =
                        (COREWEBVIEW2_PERMISSION_KIND_UNKNOWN_PERMISSION, COREWEBVIEW2_PERMISSION_STATE_DEFAULT, PWSTR::null());
                    if s.PermissionKind(&mut k).is_err() || s.PermissionState(&mut st).is_err() || s.PermissionOrigin(&mut o).is_err() {
                        continue;
                    }
                    let origin = take_pwstr(o);
                    let Some(kind) = kind_id(k) else { continue };
                    let state = match st {
                        COREWEBVIEW2_PERMISSION_STATE_ALLOW => "allow",
                        COREWEBVIEW2_PERMISSION_STATE_DENY => "block",
                        _ => continue,
                    };
                    out.push((origin.trim_end_matches('/').to_string(), kind, state));
                }
            }
        }
        out.sort();
        if let Some(f) = d2.borrow_mut().take() {
            f(out);
        }
        Ok(())
    }));
    if unsafe { p.GetNonDefaultPermissionSettings(&h) }.is_err()
        && let Some(f) = done.borrow_mut().take()
    {
        f(Vec::new());
    }
}

/// Change a site's decision: "allow", "block" or "ask" (forget it).
pub fn set(wv: &wry::WebView, origin: &str, kind: &str, state: &str, done: impl FnOnce() + 'static) {
    use webview2_com::SetPermissionStateCompletedHandler;
    use windows::core::HSTRING;
    let (Some(p), Some(k)) = (profile(wv), kind_of(kind)) else {
        done();
        return;
    };
    let st = match state {
        "allow" => COREWEBVIEW2_PERMISSION_STATE_ALLOW,
        "block" => COREWEBVIEW2_PERMISSION_STATE_DENY,
        _ => COREWEBVIEW2_PERMISSION_STATE_DEFAULT,
    };
    let done = std::rc::Rc::new(RefCell::new(Some(done)));
    let d2 = done.clone();
    let h = SetPermissionStateCompletedHandler::create(Box::new(move |_| {
        if let Some(f) = d2.borrow_mut().take() {
            f();
        }
        Ok(())
    }));
    if unsafe { p.SetPermissionState(k, &HSTRING::from(origin), st, &h) }.is_err()
        && let Some(f) = done.borrow_mut().take()
    {
        f();
    }
}
