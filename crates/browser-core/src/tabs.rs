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
    /// Where a song or video on the page was (page address, seconds), so a
    /// tab that was put to sleep continues from there instead of restarting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media: Option<(String, f64)>,
    /// The page is playing sound right now.
    #[serde(skip)]
    pub audible: bool,
    /// The user muted this tab.
    #[serde(skip)]
    pub muted: bool,
    /// The page is using the camera (1) and/or microphone (2).
    #[serde(skip)]
    pub capture: u8,
    #[serde(default = "one")]
    pub zoom: f64,
    /// The tab island this tab belongs to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub island: Option<IslandId>,
}

pub type IslandId = u32;

/// A tab island: a named, coloured group of neighbouring tabs.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Island {
    pub id: IslandId,
    pub name: String,
    pub color: String,
    #[serde(default)]
    pub collapsed: bool,
}

/// Island colours, in the order new islands use them.
pub const ISLAND_COLORS: [&str; 9] = [
    "#f97316", "#facc15", "#f9c5c5", "#9333ea", "#5865f2", "#5ff5f5", "#4ade80", "#ec4899", "#ef4444",
];

fn one() -> f64 {
    1.0
}

#[derive(Debug, Default)]
pub struct TabManager {
    tabs: Vec<Tab>,
    active: Option<TabId>,
    next_id: TabId,
    closed: Vec<Tab>,
    islands: Vec<Island>,
    next_island: IslandId,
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
            island: None,
            audible: false,
            muted: false,
            capture: 0,
            media: None,
        };
        let pos = match (after_active, self.active.and_then(|a| self.index_of(a))) {
            (true, Some(i)) => i + 1,
            _ => self.tabs.len(),
        };
        self.tabs.insert(pos, tab);
        // A link opened from a tab in an island joins that island.
        if after_active
            && let Some(isl) = self.active().and_then(|t| t.island)
        {
            self.add_to_island(id, isl);
        }
        id
    }

    /// Re-add tabs restored from a saved session (all start unloaded).
    pub fn restore(&mut self, saved: Vec<Tab>, now: u64) {
        self.restore_with_islands(saved, Vec::new(), now);
    }

    /// Re-add tabs and their islands from a saved session.
    pub fn restore_with_islands(&mut self, saved: Vec<Tab>, islands: Vec<Island>, now: u64) {
        for isl in islands {
            if !self.islands.iter().any(|i| i.id == isl.id) {
                self.next_island = self.next_island.max(isl.id + 1);
                self.islands.push(isl);
            }
        }
        for mut t in saved {
            t.id = self.next_id;
            self.next_id += 1;
            t.unloaded = true;
            t.loading = false;
            t.last_active_ms = now;
            if t.island.is_some_and(|i| !self.islands.iter().any(|x| x.id == i)) {
                t.island = None;
            }
            self.tabs.push(t);
        }
        self.prune_islands();
    }

    pub fn activate(&mut self, id: TabId, now: u64) -> bool {
        if let Some(prev) = self.active.and_then(|a| self.get_mut(a)) {
            prev.last_active_ms = now;
        }
        match self.get_mut(id) {
            Some(t) => {
                t.last_active_ms = now;
                let isl = t.island;
                self.active = Some(id);
                // Switching to a tab in a collapsed island opens the island.
                if let Some(i) = isl.and_then(|i| self.islands.iter_mut().find(|x| x.id == i)) {
                    i.collapsed = false;
                }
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
        if tab.island.is_some() {
            self.prune_islands();
        }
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

    /// A tab manager for another window: its tab ids start at `base`, so
    /// they never clash with another window's.
    pub fn with_id_base(base: TabId) -> Self {
        Self { next_id: base.max(1), ..Default::default() }
    }

    /// Take a tab out (it's moving to another window): not remembered as
    /// closed, and it leaves its island. Returns the tab, and the tab to
    /// show instead if it was the active one.
    pub fn detach(&mut self, id: TabId) -> Option<(Tab, Option<TabId>)> {
        let i = self.index_of(id)?;
        let mut tab = self.tabs.remove(i);
        if tab.island.take().is_some() {
            self.prune_islands();
        }
        let mut next = None;
        if self.active == Some(id) {
            self.active = None;
            if !self.tabs.is_empty() {
                next = Some(self.tabs[i.min(self.tabs.len() - 1)].id);
            }
        }
        Some((tab, next))
    }

    /// Add a tab taken from another window, keeping its id, at the end.
    pub fn adopt(&mut self, mut tab: Tab) -> TabId {
        tab.pinned = false;
        let id = tab.id;
        self.next_id = self.next_id.max(id + 1);
        self.tabs.push(tab);
        id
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
            // Dropped between two tabs of an island: it joins the island.
            // Dropped away from its own island: it leaves it.
            if let Some(i) = self.index_of(id) {
                let left = i.checked_sub(1).and_then(|j| self.tabs.get(j)).and_then(|t| t.island);
                let right = self.tabs.get(i + 1).and_then(|t| t.island);
                let own = self.tabs[i].island;
                if own.is_none() || (own != left && own != right) {
                    self.tabs[i].island = if left == right { left } else { None };
                }
                self.tidy_islands();
            }
        }
    }

    pub fn toggle_pin(&mut self, id: TabId) {
        if let Some(t) = self.get_mut(id) {
            t.pinned = !t.pinned;
            if t.pinned {
                t.island = None;
            }
        }
        self.tabs.sort_by_key(|t| !t.pinned);
        self.prune_islands();
    }

    // ---------------------------------------------------------- tab islands

    pub fn islands(&self) -> &[Island] {
        &self.islands
    }

    pub fn island(&self, id: IslandId) -> Option<&Island> {
        self.islands.iter().find(|i| i.id == id)
    }

    pub fn island_mut(&mut self, id: IslandId) -> Option<&mut Island> {
        self.islands.iter_mut().find(|i| i.id == id)
    }

    /// Tabs of an island, in strip order.
    pub fn island_tabs(&self, id: IslandId) -> Vec<TabId> {
        self.tabs.iter().filter(|t| t.island == Some(id)).map(|t| t.id).collect()
    }

    /// Start a new island with this tab in it.
    pub fn new_island(&mut self, tab: TabId) -> Option<IslandId> {
        self.get(tab)?;
        let id = self.next_island.max(1);
        self.next_island = id + 1;
        let used: Vec<&str> = self.islands.iter().map(|i| i.color.as_str()).collect();
        let color = ISLAND_COLORS
            .iter()
            .find(|c| !used.contains(c))
            .unwrap_or(&ISLAND_COLORS[id as usize % ISLAND_COLORS.len()]);
        self.islands.push(Island {
            id,
            name: format!("Island {id}"),
            color: color.to_string(),
            collapsed: false,
        });
        self.add_to_island(tab, id);
        Some(id)
    }

    /// Put a tab in an island, next to the island's other tabs.
    pub fn add_to_island(&mut self, tab: TabId, island: IslandId) {
        if self.island(island).is_none() {
            return;
        }
        let Some(i) = self.index_of(tab) else { return };
        let mut t = self.tabs.remove(i);
        t.pinned = false;
        t.island = Some(island);
        let pos = self
            .tabs
            .iter()
            .rposition(|x| x.island == Some(island))
            .map(|p| p + 1)
            .unwrap_or(i.min(self.tabs.len()));
        self.tabs.insert(pos, t);
        self.tabs.sort_by_key(|t| !t.pinned);
        self.prune_islands();
    }

    /// Take a tab out of its island; it moves just after the island.
    pub fn remove_from_island(&mut self, tab: TabId) {
        let Some(isl) = self.get(tab).and_then(|t| t.island) else { return };
        let i = self.index_of(tab).unwrap();
        let mut t = self.tabs.remove(i);
        t.island = None;
        let pos = self
            .tabs
            .iter()
            .rposition(|x| x.island == Some(isl))
            .map(|p| p + 1)
            .unwrap_or(i);
        self.tabs.insert(pos, t);
        self.prune_islands();
    }

    /// Drop islands that have no tabs left.
    fn prune_islands(&mut self) {
        let tabs = &self.tabs;
        self.islands.retain(|i| tabs.iter().any(|t| t.island == Some(i.id)));
    }

    /// Keep every island's tabs next to each other (after a drag).
    fn tidy_islands(&mut self) {
        let mut out: Vec<Tab> = Vec::with_capacity(self.tabs.len());
        let mut rest = std::mem::take(&mut self.tabs);
        while !rest.is_empty() {
            let t = rest.remove(0);
            if let Some(isl) = t.island {
                out.push(t);
                let mut k = 0;
                while k < rest.len() {
                    if rest[k].island == Some(isl) {
                        out.push(rest.remove(k));
                    } else {
                        k += 1;
                    }
                }
            } else {
                out.push(t);
            }
        }
        self.tabs = out;
        self.prune_islands();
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
    fn detach_and_adopt_keep_the_tab() {
        let mut a = TabManager::new();
        let one = a.open("https://a.test/", false, 0);
        let two = a.open("https://b.test/", false, 0);
        a.activate(two, 0);
        let (tab, next) = a.detach(two).unwrap();
        assert_eq!(next, Some(one));
        assert_eq!(a.len(), 1);
        assert!(a.take_closed().is_none());
        let mut b = TabManager::with_id_base(1 << 32);
        assert_eq!(b.adopt(tab), two);
        assert!(b.open("https://c.test/", false, 0) >= 1 << 32);
        assert_eq!(b.get(two).unwrap().url, "https://b.test/");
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

    #[test]
    fn islands() {
        let mut m = mgr(4);
        let ids: Vec<_> = m.tabs().iter().map(|t| t.id).collect();
        let isl = m.new_island(ids[0]).unwrap();
        m.add_to_island(ids[3], isl);
        // Island tabs sit together.
        assert_eq!(m.island_tabs(isl), vec![ids[0], ids[3]]);
        assert_eq!(m.tabs()[1].id, ids[3]);
        // A link opened from an island tab joins it.
        m.activate(ids[3], 1);
        let new = m.open("https://x.com", true, 1);
        assert_eq!(m.island_tabs(isl), vec![ids[0], ids[3], new]);
        // Collapsing, then switching to one of its tabs opens it again.
        m.island_mut(isl).unwrap().collapsed = true;
        m.activate(ids[0], 2);
        assert!(!m.island(isl).unwrap().collapsed);
        // Removing moves the tab after the island.
        m.remove_from_island(ids[0]);
        assert_eq!(m.island_tabs(isl), vec![ids[3], new]);
        assert_eq!(m.tabs()[2].id, ids[0]);
        // Dragging a tab between island tabs makes it join.
        m.move_to(ids[1], 1);
        assert_eq!(m.island_tabs(isl), vec![ids[3], ids[1], new]);
        // An island with no tabs disappears.
        for t in m.island_tabs(isl) {
            m.close(t);
        }
        assert!(m.islands().is_empty());
    }

    #[test]
    fn islands_survive_session_restore() {
        let mut m = mgr(2);
        let ids: Vec<_> = m.tabs().iter().map(|t| t.id).collect();
        let isl = m.new_island(ids[1]).unwrap();
        m.island_mut(isl).unwrap().name = "Work".into();
        let json = serde_json::to_string(&(m.session(), m.islands().to_vec())).unwrap();
        let (tabs, islands): (Vec<Tab>, Vec<Island>) = serde_json::from_str(&json).unwrap();
        let mut r = TabManager::new();
        r.restore_with_islands(tabs, islands, 0);
        assert_eq!(r.islands()[0].name, "Work");
        assert_eq!(r.island_tabs(isl).len(), 1);
    }
}
