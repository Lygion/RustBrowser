//! Tab model. Holds no webviews: the shell maps `TabId`s to live webviews
//! and drops a webview whenever its tab is unloaded.

use serde::{Deserialize, Serialize};

pub type TabId = u64;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Tab {
    pub id: TabId,
    pub url: String,
    pub title: String,
    #[serde(default)]
    pub pinned: bool,
    /// True when the tab has no live webview (unloaded to save memory, or
    /// restored from the last session and not yet visited).
    #[serde(skip)]
    pub unloaded: bool,
    #[serde(skip)]
    pub loading: bool,
    #[serde(skip)]
    pub last_active_ms: u64,
    #[serde(default = "one")]
    pub zoom: f64,
}

fn one() -> f64 {
    1.0
}

#[derive(Debug, Default)]
pub struct TabManager {
    tabs: Vec<Tab>,
    active: Option<TabId>,
    next_id: TabId,
    closed: Vec<Tab>,
}

const MAX_CLOSED: usize = 25;

impl TabManager {
    pub fn new() -> Self {
        Self { next_id: 1, ..Default::default() }
    }

    pub fn tabs(&self) -> &[Tab] {
        &self.tabs
    }
    pub fn active_id(&self) -> Option<TabId> {
        self.active
    }
    pub fn active(&self) -> Option<&Tab> {
        self.active.and_then(|id| self.get(id))
    }
    pub fn get(&self, id: TabId) -> Option<&Tab> {
        self.tabs.iter().find(|t| t.id == id)
    }
    pub fn get_mut(&mut self, id: TabId) -> Option<&mut Tab> {
        self.tabs.iter_mut().find(|t| t.id == id)
    }
    pub fn len(&self) -> usize {
        self.tabs.len()
    }
    pub fn is_empty(&self) -> bool {
        self.tabs.is_empty()
    }
    fn index_of(&self, id: TabId) -> Option<usize> {
        self.tabs.iter().position(|t| t.id == id)
    }

    /// Open a tab. `after_active` inserts it right after the current tab
    /// (links opened from a page); otherwise it goes to the end.
    pub fn open(&mut self, url: &str, after_active: bool, now: u64) -> TabId {
        let id = self.next_id;
        self.next_id += 1;
        let tab = Tab {
            id,
            url: url.to_string(),
            title: String::new(),
            pinned: false,
            unloaded: true,
            loading: false,
            last_active_ms: now,
            zoom: 1.0,
        };
        let pos = match (after_active, self.active.and_then(|a| self.index_of(a))) {
            (true, Some(i)) => i + 1,
            _ => self.tabs.len(),
        };
        self.tabs.insert(pos, tab);
        id
    }

    /// Re-add tabs restored from a saved session (all start unloaded).
    pub fn restore(&mut self, saved: Vec<Tab>, now: u64) {
        for mut t in saved {
            t.id = self.next_id;
            self.next_id += 1;
            t.unloaded = true;
            t.loading = false;
            t.last_active_ms = now;
            self.tabs.push(t);
        }
    }

    pub fn activate(&mut self, id: TabId, now: u64) -> bool {
        if let Some(prev) = self.active.and_then(|a| self.get_mut(a)) {
            prev.last_active_ms = now;
        }
        match self.get_mut(id) {
            Some(t) => {
                t.last_active_ms = now;
                self.active = Some(id);
                true
            }
            None => false,
        }
    }

    /// Close a tab. Returns the tab that should become active, if the closed
    /// tab was active (its right neighbour, else its left one).
    pub fn close(&mut self, id: TabId) -> Option<TabId> {
        let i = self.index_of(id)?;
        let tab = self.tabs.remove(i);
        if tab.url != crate::NEWTAB_URL {
            self.closed.push(tab);
            if self.closed.len() > MAX_CLOSED {
                self.closed.remove(0);
            }
        }
        if self.active == Some(id) {
            self.active = None;
            if self.tabs.is_empty() {
                return None;
            }
            return Some(self.tabs[i.min(self.tabs.len() - 1)].id);
        }
        None
    }

    /// Pop the most recently closed tab (for Ctrl+Shift+T).
    pub fn take_closed(&mut self) -> Option<Tab> {
        self.closed.pop()
    }

    /// Tab `offset` positions away from the active one, wrapping around.
    pub fn cycle(&self, offset: isize) -> Option<TabId> {
        let n = self.tabs.len() as isize;
        if n == 0 {
            return None;
        }
        let i = self.active.and_then(|a| self.index_of(a)).unwrap_or(0) as isize;
        Some(self.tabs[(i + offset).rem_euclid(n) as usize].id)
    }

    /// Tab by 0-based position; `usize::MAX` means the last tab.
    pub fn nth(&self, n: usize) -> Option<TabId> {
        if n == usize::MAX {
            return self.tabs.last().map(|t| t.id);
        }
        self.tabs.get(n).map(|t| t.id)
    }

    /// Move a tab to a new position (drag and drop). Pinned tabs stay in
    /// front of unpinned ones.
    pub fn move_to(&mut self, id: TabId, to: usize) {
        if let Some(i) = self.index_of(id) {
            let t = self.tabs.remove(i);
            let to = to.min(self.tabs.len());
            self.tabs.insert(to, t);
            self.tabs.sort_by_key(|t| !t.pinned); // stable sort keeps order
        }
    }

    pub fn toggle_pin(&mut self, id: TabId) {
        if let Some(t) = self.get_mut(id) {
            t.pinned = !t.pinned;
        }
        self.tabs.sort_by_key(|t| !t.pinned);
    }

    /// Tabs worth saving for session restore.
    pub fn session(&self) -> Vec<Tab> {
        self.tabs
            .iter()
            .filter(|t| t.url != crate::NEWTAB_URL)
            .cloned()
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mgr(n: usize) -> TabManager {
        let mut m = TabManager::new();
        for i in 0..n {
            let id = m.open(&format!("https://{i}.com"), false, 0);
            m.activate(id, 0);
        }
        m
    }

    #[test]
    fn close_active_picks_right_neighbour_then_left() {
        let mut m = mgr(3);
        let ids: Vec<_> = m.tabs().iter().map(|t| t.id).collect();
        m.activate(ids[1], 1);
        assert_eq!(m.close(ids[1]), Some(ids[2]));
        m.activate(ids[2], 2);
        assert_eq!(m.close(ids[2]), Some(ids[0]));
        m.activate(ids[0], 3);
        assert_eq!(m.close(ids[0]), None);
        assert!(m.is_empty());
    }

    #[test]
    fn reopen_closed() {
        let mut m = mgr(2);
        let id = m.tabs()[0].id;
        m.close(id);
        assert_eq!(m.take_closed().unwrap().url, "https://0.com");
        assert!(m.take_closed().is_none());
    }

    #[test]
    fn cycle_wraps() {
        let m = mgr(3);
        let ids: Vec<_> = m.tabs().iter().map(|t| t.id).collect();
        assert_eq!(m.cycle(1), Some(ids[0]));
        assert_eq!(m.cycle(-1), Some(ids[1]));
        assert_eq!(m.nth(usize::MAX), Some(ids[2]));
    }

    #[test]
    fn open_after_active() {
        let mut m = mgr(3);
        let first = m.tabs()[0].id;
        m.activate(first, 5);
        let new = m.open("https://x.com", true, 5);
        assert_eq!(m.tabs()[1].id, new);
    }

    #[test]
    fn pinned_tabs_stay_in_front() {
        let mut m = mgr(3);
        let last = m.tabs()[2].id;
        m.toggle_pin(last);
        assert_eq!(m.tabs()[0].id, last);
        m.move_to(last, 2);
        assert_eq!(m.tabs()[0].id, last);
    }
}
