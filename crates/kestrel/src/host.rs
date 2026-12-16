//! Platform glue for embedding several webviews in one window.
//!
//! Windows and macOS embed webviews as native child views. On Linux, wry's
//! GTK backend places them in a `gtk::Fixed` container so they can be
//! positioned freely (this also works on Wayland, unlike X11 child windows).

use tao::window::Window;
use wry::{WebView, WebViewBuilder};

pub struct Host {
    pub window: Window,
    #[cfg(target_os = "linux")]
    fixed: gtk::Fixed,
}

pub fn init() -> wry::Result<()> {
    Ok(())
}

impl Host {
    pub fn new(window: Window) -> Self {
        #[cfg(target_os = "linux")]
        {
            use gtk::prelude::*;
            use tao::platform::unix::WindowExtUnix;
            let fixed = gtk::Fixed::new();
            let vbox = window.default_vbox().expect("tao window has no GTK vbox");
            vbox.pack_start(&fixed, true, true, 0);
            fixed.show_all();
            Self { window, fixed }
        }
        #[cfg(not(target_os = "linux"))]
        Self { window }
    }

    pub fn build(&self, builder: WebViewBuilder<'_>) -> wry::Result<WebView> {
        #[cfg(target_os = "linux")]
        {
            use wry::WebViewBuilderExtUnix;
            builder.build_gtk(&self.fixed)
        }
        #[cfg(not(target_os = "linux"))]
        builder.build_as_child(&self.window)
    }
}

/// Light-weight settings for the browser UI webview: it is a static bar, so it
/// doesn't need GPU compositing. On Linux this keeps its web process small.
pub fn tune_ui_webview(_wv: &WebView) {
    #[cfg(target_os = "linux")]
    {
        use webkit2gtk::{HardwareAccelerationPolicy, SettingsExt, WebViewExt};
        use wry::WebViewExtUnix;
        if let Some(settings) = WebViewExt::settings(&_wv.webview()) {
            settings.set_hardware_acceleration_policy(HardwareAccelerationPolicy::Never);
            settings.set_enable_page_cache(false);
        }
    }
}

/// Tell the engine whether a tab is in the foreground. On Windows, WebView2
/// trims a background tab's memory (it pages out caches and discards what it
/// can rebuild) while still keeping the page alive. No-op elsewhere.
pub fn set_foreground(_wv: &WebView, _foreground: bool) {
    #[cfg(target_os = "windows")]
    {
        use wry::{MemoryUsageLevel, WebViewExtWindows};
        let level = if _foreground { MemoryUsageLevel::Normal } else { MemoryUsageLevel::Low };
        let _ = _wv.set_memory_usage_level(level);
    }
}

/// Is the tab's page playing sound right now? (Windows; false elsewhere.)
pub fn is_playing_audio(_wv: &WebView) -> bool {
    #[cfg(target_os = "windows")]
    unsafe {
        use webview2_com::Microsoft::Web::WebView2::Win32::*;
        use windows::core::Interface;
        use wry::WebViewExtWindows;
        if let Ok(c8) = _wv.webview().cast::<ICoreWebView2_8>() {
            let mut playing = windows_core::BOOL::default();
            return c8.IsDocumentPlayingAudio(&mut playing).is_ok() && playing.as_bool();
        }
    }
    false
}

/// Suspend a hidden tab's page (timers, scripts and rendering stop, and the
/// engine releases what it can) unless it is playing audio. WebView2 resumes
/// it automatically when the tab is shown again. Returns true if requested.
pub fn try_suspend(_wv: &WebView) -> bool {
    #[cfg(target_os = "windows")]
    unsafe {
        use webview2_com::Microsoft::Web::WebView2::Win32::*;
        use webview2_com::TrySuspendCompletedHandler;
        use windows::core::Interface;
        use wry::WebViewExtWindows;
        if is_playing_audio(_wv) {
            return false;
        }
        let core = _wv.webview();
        if let Ok(c3) = core.cast::<ICoreWebView2_3>() {
            return c3.TrySuspend(&TrySuspendCompletedHandler::create(Box::new(|_, _| Ok(())))).is_ok();
        }
    }
    false
}

/// Engine options shared by every webview. On Windows these become WebView2
/// browser arguments, which must be identical for all webviews in a profile.
#[derive(Clone)]
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub struct EngineOptions {
    /// The WebView2 environment created with the first webview. Every later
    /// webview reuses it, which skips a per-tab environment setup round trip.
    #[cfg(target_os = "windows")]
    pub env: std::cell::RefCell<Option<webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Environment>>,
    pub dark: bool,
    pub gpu: bool,
    pub cache_dir: std::path::PathBuf,
    pub cache_bytes: u64,
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
impl EngineOptions {
    /// Chromium switches for WebView2.
    pub fn browser_args(&self) -> String {
        // Hide Edge's mini-menu and PDF toolbar UI. (SmartScreen stays on.)
        let mut a = String::from("--disable-features=msWebOOUI,msPdfOOUI");
        // Back/forward cache: Back and Forward restore the page from memory
        // instantly instead of reloading it.
        a.push_str(" --enable-features=BackForwardCache");
        if self.gpu {
            // Rasterize pages on the GPU and hand tiles straight to the
            // compositor without a CPU copy; decode video on the GPU.
            a.push_str(" --enable-gpu-rasterization --enable-zero-copy --enable-accelerated-video-decode");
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
pub fn platform_builder<'a>(b: WebViewBuilder<'a>, _opts: &EngineOptions) -> WebViewBuilder<'a> {
    #[cfg(target_os = "windows")]
    {
        use wry::{Theme, WebViewBuilderExtWindows};
        let b = match _opts.env.borrow().clone() {
            Some(env) => b.with_environment(env),
            None => b,
        };
        b.with_additional_browser_args(_opts.browser_args())
            // Dark/light scrollbars and form controls to match the UI.
            .with_theme(if _opts.dark { Theme::Dark } else { Theme::Light })
    }
    #[cfg(not(target_os = "windows"))]
    b
}

/// Remember the environment of the first webview so the rest share it.
pub fn remember_environment(_wv: &WebView, _opts: &EngineOptions) {
    #[cfg(target_os = "windows")]
    {
        use wry::WebViewExtWindows;
        if _opts.env.borrow().is_none() {
            *_opts.env.borrow_mut() = Some(_wv.environment());
        }
    }
}

/// After a page webview is created: apply the GPU setting on Linux.
pub fn tune_tab_webview(_wv: &WebView, _opts: &EngineOptions) {
    #[cfg(target_os = "linux")]
    {
        use webkit2gtk::{HardwareAccelerationPolicy, SettingsExt, WebViewExt};
        use wry::WebViewExtUnix;
        if let Some(settings) = WebViewExt::settings(&_wv.webview()) {
            settings.set_hardware_acceleration_policy(if _opts.gpu {
                HardwareAccelerationPolicy::Always
            } else {
                HardwareAccelerationPolicy::Never
            });
            settings.set_enable_webgl(_opts.gpu);
        }
    }
}
