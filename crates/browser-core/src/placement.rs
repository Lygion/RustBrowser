//! Where the window was when the browser closed, so it reopens there.
//! Physical pixels, so it is right on every monitor and scale setting.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Placement {
    /// Top-left corner of the window (not maximized).
    pub x: i32,
    pub y: i32,
    /// Inner size of the window (not maximized).
    pub w: u32,
    pub h: u32,
    pub maximized: bool,
}

/// A monitor's area: x, y, width, height.
pub type Area = (i32, i32, u32, u32);

impl Placement {
    pub fn load(path: &std::path::Path) -> Option<Self> {
        let p: Self = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
        (p.w >= 200 && p.h >= 150 && p.w <= 20_000 && p.h <= 20_000).then_some(p)
    }

    pub fn save(&self, path: &std::path::Path) -> std::io::Result<()> {
        crate::write_atomic(path, &serde_json::to_vec(self)?)
    }

    /// True if enough of the window's top edge is on one of `monitors` to
    /// grab it (a monitor may have been unplugged since).
    pub fn visible_on(&self, monitors: &[Area]) -> bool {
        monitors.iter().any(|&(mx, my, mw, mh)| {
            let (l, r) = (self.x.max(mx), (self.x + self.w as i32).min(mx + mw as i32));
            let top_inside = self.y >= my - 8 && self.y < my + mh as i32 - 40;
            top_inside && r - l >= 120
        })
    }

    /// The window shrunk to fit inside the monitor it is mostly on.
    pub fn clamped_to(&self, (mx, my, mw, mh): Area) -> Self {
        let w = self.w.min(mw);
        let h = self.h.min(mh);
        Self { w, h, ..*self }.with_pos(
            self.x.clamp(mx, mx + mw as i32 - w as i32),
            self.y.clamp(my, my + mh as i32 - h as i32),
        )
    }

    fn with_pos(self, x: i32, y: i32) -> Self {
        Self { x, y, ..self }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visibility_and_clamp() {
        let screens = [(0, 0, 1920, 1080), (1920, 0, 2560, 1440)];
        let p = Placement { x: 2000, y: 100, w: 1280, h: 820, maximized: false };
        assert!(p.visible_on(&screens));
        assert!(!p.visible_on(&screens[..1]), "second monitor unplugged");
        let off = Placement { x: 100, y: 1070, ..p };
        assert!(!off.visible_on(&screens), "title bar off the bottom");
        let big = Placement { x: -50, y: 0, w: 4000, h: 3000, maximized: false };
        assert_eq!(big.clamped_to(screens[0]), Placement { x: 0, y: 0, w: 1920, h: 1080, maximized: false });
        let dir = std::env::temp_dir().join(format!("rb-place-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("window.json");
        p.save(&f).unwrap();
        assert_eq!(Placement::load(&f), Some(p));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
