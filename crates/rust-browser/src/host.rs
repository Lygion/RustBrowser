//! WebView2 glue: embedding several webviews in one window as native child
//! views, plus the WebView2-specific tuning (memory levels, suspend, engine
//! switches, shared environment).

use tao::window::Window;
use wry::{WebView, WebViewBuilder};

pub struct Host {
    pub window: Window,
}

impl Host {
    pub fn new(window: Window) -> Self {
        Self { window }
    }

    pub fn build(&self, builder: WebViewBuilder<'_>) -> wry::Result<WebView> {
        builder.build_as_child(&self.window)
    }
}

/// Tell the engine whether a tab is in the foreground. On Windows, WebView2
/// trims a background tab's memory (it pages out caches and discards what it
/// can rebuild) while still keeping the page alive.
pub fn set_foreground(wv: &WebView, foreground: bool) {
    {
        use wry::{MemoryUsageLevel, WebViewExtWindows};
        let level = if foreground {
            MemoryUsageLevel::Normal
        } else {
            MemoryUsageLevel::Low
        };
        let _ = wv.set_memory_usage_level(level);
    }
}

/// Is the tab's page playing sound right now?
pub fn is_playing_audio(wv: &WebView) -> bool {
    unsafe {
        use webview2_com::Microsoft::Web::WebView2::Win32::*;
        use windows::core::Interface;
        use wry::WebViewExtWindows;
        if let Ok(c8) = wv.webview().cast::<ICoreWebView2_8>() {
            let mut playing = windows_core::BOOL::default();
            return c8.IsDocumentPlayingAudio(&mut playing).is_ok() && playing.as_bool();
        }
    }
    false
}

/// Suspend a hidden tab's page (timers, scripts and rendering stop, and the
/// engine releases what it can) unless it is playing audio. WebView2 resumes
/// it automatically when the tab is shown again. Returns true if requested.
pub fn try_suspend(wv: &WebView) -> bool {
    unsafe {
        use webview2_com::Microsoft::Web::WebView2::Win32::*;
        use webview2_com::TrySuspendCompletedHandler;
        use windows::core::Interface;
        use wry::WebViewExtWindows;
        if is_playing_audio(wv) {
            return false;
        }
        let core = wv.webview();
        if let Ok(c3) = core.cast::<ICoreWebView2_3>() {
            return c3
                .TrySuspend(&TrySuspendCompletedHandler::create(Box::new(|_, _| Ok(()))))
                .is_ok();
        }
    }
    false
}

/// Engine options shared by every webview. On Windows these become WebView2
/// browser arguments, which must be identical for all webviews in a profile.
#[derive(Clone)]
pub struct EngineOptions {
    /// The WebView2 environment created with the first webview. Every later
    /// webview reuses it, which skips a per-tab environment setup round trip.
    pub env: std::cell::RefCell<
        Option<webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Environment>,
    >,
    pub dark: bool,
    pub gpu: bool,
    pub cache_dir: std::path::PathBuf,
    pub cache_bytes: u64,
    /// Browser extensions (Bitwarden) on for this profile.
    pub extensions: bool,
}

impl EngineOptions {
    /// Chromium switches for WebView2.
    pub fn browser_args(&self) -> String {
        // Hide Edge's mini-menu and PDF toolbar UI. (SmartScreen stays on.)
        let mut a = String::from("--disable-features=msWebOOUI,msPdfOOUI");
        // Back/forward cache: Back and Forward restore the page from memory
        // instantly instead of reloading it.
        // HTTP/3 (QUIC) for sites that offer it (also Edge's default).
        a.push_str(" --enable-features=BackForwardCache --enable-quic");
        if self.gpu {
            // Rasterize pages on the GPU and hand tiles straight to the
            // compositor without a CPU copy; decode video on the GPU.
            a.push_str(
                " --enable-gpu-rasterization --enable-zero-copy --enable-accelerated-video-decode",
            );
        } else {
            a.push_str(" --disable-gpu --disable-gpu-compositing");
        }
        let dir = self.cache_dir.display().to_string();
        if dir.contains(' ') {
            a.push_str(&format!(" --disk-cache-dir=\"{dir}\""));
        } else {
            a.push_str(&format!(" --disk-cache-dir={dir}"));
        }
        a.push_str(&format!(" --disk-cache-size={}", self.cache_bytes));
        a
    }
}

/// Platform-specific builder options applied to every webview.
pub fn platform_builder<'a>(b: WebViewBuilder<'a>, opts: &EngineOptions) -> WebViewBuilder<'a> {
    {
        use wry::{Theme, WebViewBuilderExtWindows};
        let b = match opts.env.borrow().clone() {
            Some(env) => b.with_environment(env),
            None => b,
        };
        b.with_additional_browser_args(opts.browser_args())
            .with_browser_extensions_enabled(opts.extensions)
            // Dark/light scrollbars and form controls to match the UI.
            .with_theme(if opts.dark { Theme::Dark } else { Theme::Light })
    }
}

/// Remember the environment of the first webview so the rest share it.
pub fn remember_environment(wv: &WebView, opts: &EngineOptions) {
    {
        use wry::WebViewExtWindows;
        if opts.env.borrow().is_none() {
            *opts.env.borrow_mut() = Some(wv.environment());
        }
    }
}

/// Call `f` with the page's address whenever it changes, including changes
/// made by the page itself (single-page sites using pushState or #links),
/// which don't start a new page load. Also fires on back/forward.
/// `f` gets the address and whether the page changed it itself (no load).
pub fn on_url_changed(wv: &WebView, f: impl Fn(String, bool) + 'static) {
    use webview2_com::{HistoryChangedEventHandler, SourceChangedEventHandler, take_pwstr};
    use windows::core::PWSTR;
    use wry::WebViewExtWindows;
    let core = wv.webview();
    let f = std::rc::Rc::new(f);
    let read = move |c: &webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2| {
        let mut p = PWSTR::null();
        unsafe { c.Source(&mut p) }.ok().map(|_| take_pwstr(p))
    };
    let (f1, f2, r1, r2) = (f.clone(), f, read, read);
    let (mut t1, mut t2) = (Default::default(), Default::default());
    unsafe {
        let _ = core.add_SourceChanged(
            &SourceChangedEventHandler::create(Box::new(move |s, args| {
                let mut new_doc = windows::core::BOOL::from(true);
                if let Some(a) = &args {
                    let _ = a.IsNewDocument(&mut new_doc);
                }
                if let Some(u) = s.as_ref().and_then(&r1) {
                    f1(u, !new_doc.as_bool());
                }
                Ok(())
            })),
            &mut t1,
        );
        let _ = core.add_HistoryChanged(
            &HistoryChangedEventHandler::create(Box::new(move |s, _| {
                if let Some(u) = s.as_ref().and_then(&r2) {
                    f2(u, false);
                }
                Ok(())
            })),
            &mut t2,
        );
    }
}

/// Browser shortcuts pressed while a page has focus. The engine reports the
/// real key press before the page sees it; `f` gets the command and the
/// page never sees the key. Escape is reported as "escape" and is still
/// passed on to the page.
pub fn on_shortcut(wv: &WebView, f: impl Fn(&'static str) + 'static) {
    use webview2_com::AcceleratorKeyPressedEventHandler;
    use webview2_com::Microsoft::Web::WebView2::Win32::*;
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_CONTROL, VK_SHIFT};
    use wry::WebViewExtWindows;
    let controller = wv.controller();
    let mut token = Default::default();
    unsafe {
        let _ = controller.add_AcceleratorKeyPressed(
            &AcceleratorKeyPressedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let mut kind = COREWEBVIEW2_KEY_EVENT_KIND::default();
                args.KeyEventKind(&mut kind)?;
                if kind != COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN
                    && kind != COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN
                {
                    return Ok(());
                }
                let mut vk = 0u32;
                args.VirtualKey(&mut vk)?;
                if vk == 0x1B {
                    f("escape");
                    return Ok(());
                }
                let mut status = COREWEBVIEW2_PHYSICAL_KEY_STATUS::default();
                args.PhysicalKeyStatus(&mut status)?;
                let down = |k: windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY| {
                    (GetKeyState(k.0 as i32) as u16 & 0x8000) != 0
                };
                let (ctrl, shift, alt) = (down(VK_CONTROL), down(VK_SHIFT), status.IsMenuKeyDown.as_bool());
                if let Some(cmd) = browser_core::shortcuts::command(vk, ctrl, alt, shift) {
                    let repeat = status.WasKeyDown.as_bool();
                    if !repeat || browser_core::shortcuts::repeats(cmd) {
                        f(cmd);
                    }
                    args.SetHandled(true)?;
                }
                Ok(())
            })),
            &mut token,
        );
    }
}

/// Mute or unmute a webview (a page loading ahead of time stays silent).
pub fn set_muted(wv: &WebView, muted: bool) {
    unsafe {
        use webview2_com::Microsoft::Web::WebView2::Win32::*;
        use windows::core::Interface;
        use wry::WebViewExtWindows;
        if let Ok(c8) = wv.webview().cast::<ICoreWebView2_8>() {
            let _ = c8.SetIsMuted(muted);
        }
    }
}

/// The page's current title.
pub fn title(wv: &WebView) -> String {
    unsafe {
        use webview2_com::take_pwstr;
        use windows::core::PWSTR;
        use wry::WebViewExtWindows;
        let mut p = PWSTR::null();
        if wv.webview().DocumentTitle(&mut p).is_ok() {
            return take_pwstr(p);
        }
    }
    String::new()
}

/// Tell `f` when the page starts or stops playing sound.
pub fn on_audio_changed(wv: &WebView, f: impl Fn(bool) + 'static) {
    use webview2_com::IsDocumentPlayingAudioChangedEventHandler;
    use webview2_com::Microsoft::Web::WebView2::Win32::*;
    use windows::core::Interface;
    use wry::WebViewExtWindows;
    let Ok(c8) = wv.webview().cast::<ICoreWebView2_8>() else { return };
    let mut token = Default::default();
    unsafe {
        let _ = c8.add_IsDocumentPlayingAudioChanged(
            &IsDocumentPlayingAudioChangedEventHandler::create(Box::new(move |s, _| {
                if let Some(c) = s.as_ref().and_then(|s| s.cast::<ICoreWebView2_8>().ok()) {
                    let mut playing = windows_core::BOOL::default();
                    if c.IsDocumentPlayingAudio(&mut playing).is_ok() {
                        f(playing.as_bool());
                    }
                }
                Ok(())
            })),
            &mut token,
        );
    }
}

/// Unsticks a service worker that never starts.
///
/// A WebView2 bug: with a request filter installed (the ad blocker's), a
/// site's service worker can get stuck "starting" (Gmail's does). Every
/// request it should answer then waits forever: icons and pictures never
/// arrive and the page never finishes loading. Microsoft's issue tracker
/// (WebView2Feedback #5764) found that stopping the stuck worker through the
/// DevTools protocol frees it: it starts again normally on the next request.
///
/// `start` asks the engine for the state of the site's workers; `finish`,
/// a moment later, stops the ones still starting and stops listening.
pub struct SwWatch {
    states: std::rc::Rc<std::cell::RefCell<std::collections::HashMap<String, String>>>,
    token: i64,
}

impl SwWatch {
    pub fn start(wv: &WebView) -> Option<SwWatch> {
        use webview2_com::{CallDevToolsProtocolMethodCompletedHandler, DevToolsProtocolEventReceivedEventHandler, take_pwstr};
        use windows::core::{HSTRING, PWSTR};
        use wry::WebViewExtWindows;
        let core = wv.webview();
        let states: std::rc::Rc<std::cell::RefCell<std::collections::HashMap<String, String>>> = Default::default();
        let mut token = 0i64;
        unsafe {
            let recv = core.GetDevToolsProtocolEventReceiver(&HSTRING::from("ServiceWorker.workerVersionUpdated")).ok()?;
            let st = states.clone();
            recv.add_DevToolsProtocolEventReceived(
                &DevToolsProtocolEventReceivedEventHandler::create(Box::new(move |_, args| {
                    let Some(args) = args else { return Ok(()) };
                    let mut p = PWSTR::null();
                    args.ParameterObjectAsJson(&mut p)?;
                    let v: serde_json::Value = serde_json::from_str(&take_pwstr(p)).unwrap_or_default();
                    for ver in v["versions"].as_array().into_iter().flatten() {
                        if let (Some(id), Some(s)) = (ver["versionId"].as_str(), ver["runningStatus"].as_str()) {
                            st.borrow_mut().insert(id.to_string(), s.to_string());
                        }
                    }
                    Ok(())
                })),
                &mut token,
            )
            .ok()?;
            core.CallDevToolsProtocolMethod(
                &HSTRING::from("ServiceWorker.enable"),
                &HSTRING::from("{}"),
                &CallDevToolsProtocolMethodCompletedHandler::create(Box::new(|_, _| Ok(()))),
            )
            .ok()?;
        }
        Some(SwWatch { states, token })
    }

    /// Stop the workers still starting; returns how many.
    pub fn finish(self, wv: &WebView) -> usize {
        use webview2_com::CallDevToolsProtocolMethodCompletedHandler;
        use windows::core::HSTRING;
        use wry::WebViewExtWindows;
        let core = wv.webview();
        let stuck: Vec<String> = self
            .states
            .borrow()
            .iter()
            .filter(|(_, s)| s.as_str() == "starting")
            .map(|(id, _)| id.clone())
            .collect();
        unsafe {
            for id in &stuck {
                let _ = core.CallDevToolsProtocolMethod(
                    &HSTRING::from("ServiceWorker.stopWorker"),
                    &HSTRING::from(serde_json::json!({ "versionId": id }).to_string()),
                    &CallDevToolsProtocolMethodCompletedHandler::create(Box::new(|_, _| Ok(()))),
                );
            }
            let _ = core.CallDevToolsProtocolMethod(
                &HSTRING::from("ServiceWorker.disable"),
                &HSTRING::from("{}"),
                &CallDevToolsProtocolMethodCompletedHandler::create(Box::new(|_, _| Ok(()))),
            );
            if let Ok(recv) = core.GetDevToolsProtocolEventReceiver(&HSTRING::from("ServiceWorker.workerVersionUpdated")) {
                let _ = recv.remove_DevToolsProtocolEventReceived(self.token);
            }
        }
        stuck.len()
    }
}

/// Wake a suspended webview now (it would otherwise wake only when shown).
pub fn resume(wv: &WebView) {
    unsafe {
        use webview2_com::Microsoft::Web::WebView2::Win32::*;
        use windows::core::Interface;
        use wry::WebViewExtWindows;
        if let Ok(c3) = wv.webview().cast::<ICoreWebView2_3>() {
            let _ = c3.Resume();
        }
    }
}
