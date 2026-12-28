//! Keeping an extension's page inside the panel.
//!
//! An extension believes its panel is a window of its own. When it "focuses"
//! that window it also gives it a size and a place on the screen, and the
//! engine then moves the page out of the panel while still reporting it as
//! open and visible. Nothing tells the app, so it has to look.

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::UI::WindowsAndMessaging::{GW_CHILD, GetWindow, GetWindowRect};
use wry::WebViewExtWindows;

#[derive(Debug, PartialEq, Eq)]
pub enum State {
    InPlace,
    /// It had been moved or resized, and is back in the panel.
    PutBack,
    /// The extension closed its "window", or its process ended.
    Gone,
}

/// Look at the panel's page, and put it back if it was moved.
pub fn check(v: &wry::WebView) -> State {
    unsafe {
        let c = v.controller();
        let mut parent = HWND::default();
        if c.ParentWindow(&mut parent).is_err() {
            return State::Gone;
        }
        // The engine's frame fills the panel, and the page's own window
        // should fill that frame.
        let Ok(frame) = GetWindow(parent, GW_CHILD) else { return State::InPlace };
        let Ok(page) = GetWindow(frame, GW_CHILD) else { return State::InPlace };
        let (mut a, mut b) = (RECT::default(), RECT::default());
        if GetWindowRect(frame, &mut a).is_err() || GetWindowRect(page, &mut b).is_err() || a == b {
            return State::InPlace;
        }
        // The engine ignores bounds equal to the ones it already has.
        let full = RECT { left: 0, top: 0, right: a.right - a.left, bottom: a.bottom - a.top };
        let _ = c.SetBounds(RECT { bottom: full.bottom - 1, ..full });
        let _ = c.SetBounds(full);
        State::PutBack
    }
}
