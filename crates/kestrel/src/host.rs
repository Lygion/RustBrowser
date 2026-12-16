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

/// Platform-specific builder options applied to every webview.
pub fn platform_builder<'a>(b: WebViewBuilder<'a>, _dark: bool) -> WebViewBuilder<'a> {
    #[cfg(target_os = "windows")]
    {
        use wry::{Theme, WebViewBuilderExtWindows};
        // Dark/light scrollbars and form controls to match the UI.
        b.with_theme(if _dark { Theme::Dark } else { Theme::Light })
    }
    #[cfg(not(target_os = "windows"))]
    b
}
