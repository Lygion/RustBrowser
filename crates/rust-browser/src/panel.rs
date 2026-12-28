//! Keeping an extension's page inside the panel.
//!
//! An extension believes its panel is a window of its own. When it "focuses"
//! that window it also gives it a size and a place on the screen, and the
//! engine then moves the page out of the panel while still reporting it as
//! open and visible. Nothing tells the app, so it has to look.

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::UI::WindowsAndMessaging::{GW_CHILD, GetWindow, GetWindowRect};
use wry::WebViewExtWindows;

/// If the page was moved or resized away from its panel, put it back.
/// True when it had to be.
pub fn keep_in_place(v: &wry::WebView) -> bool {
    unsafe {
        let c = v.controller();
        let mut parent = HWND::default();
        if c.ParentWindow(&mut parent).is_err() {
            return false;
        }
        // The engine's frame fills the panel, and the page's own window
        // should fill that frame.
        let Ok(frame) = GetWindow(parent, GW_CHILD) else { return false };
        let Ok(page) = GetWindow(frame, GW_CHILD) else { return false };
        let (mut a, mut b) = (RECT::default(), RECT::default());
        if GetWindowRect(frame, &mut a).is_err() || GetWindowRect(page, &mut b).is_err() || a == b {
            return false;
        }
        // The engine ignores bounds equal to the ones it already has.
        let full = RECT { left: 0, top: 0, right: a.right - a.left, bottom: a.bottom - a.top };
        let _ = c.SetBounds(RECT { bottom: full.bottom - 1, ..full });
        let _ = c.SetBounds(full);
        true
    }
}

/// Call `f` when the page is gone for good: the extension closed its
/// "window", or its process ended.
pub fn on_gone(v: &wry::WebView, f: impl Fn() + 'static) {
    use webview2_com::ProcessFailedEventHandler;
    let mut token = Default::default();
    unsafe {
        let _ = v.webview().add_ProcessFailed(
            &ProcessFailedEventHandler::create(Box::new(move |_, _| {
                f();
                Ok(())
            })),
            &mut token,
        );
    }
}
