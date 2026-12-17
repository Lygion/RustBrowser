//! Automatic memory saving.
//!
//! The most effective way to keep a browser's memory low is not to keep pages
//! alive that nobody is looking at. Rust Browser unloads (destroys the webview of)
//! background tabs that have been idle for a while, and caps how many
//! background tabs stay loaded at once. An unloaded tab keeps its URL and
//! title and reloads instantly when you switch back to it. There is no panel
//! and nothing to tune unless you want to: both limits live in settings.

use crate::tabs::{TabId, TabManager};

/// Which loaded tabs to unload right now.
///
/// * Never the active tab, never a pinned tab, never a tab still loading.
/// * Any background tab idle longer than `idle_ms` (0 disables this rule).
/// * Then, if more than `max_loaded` background tabs remain loaded, the least
///   recently used ones beyond that cap (0 disables this rule).
pub fn unload_candidates(tabs: &TabManager, now: u64, idle_ms: u64, max_loaded: usize) -> Vec<TabId> {
    let active = tabs.active_id();
    let mut bg: Vec<_> = tabs
        .tabs()
        .iter()
        .filter(|t| Some(t.id) != active && !t.unloaded && !t.pinned && !t.loading)
        .collect();
    // Most recently used first.
    bg.sort_by_key(|t| std::cmp::Reverse(t.last_active_ms));

    let mut out = Vec::new();
    let mut kept = 0usize;
    for t in bg {
        let idle = idle_ms > 0 && now.saturating_sub(t.last_active_ms) > idle_ms;
        let over_cap = max_loaded > 0 && kept >= max_loaded;
        if idle || over_cap {
            out.push(t.id);
        } else {
            kept += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> (TabManager, Vec<TabId>) {
        let mut m = TabManager::new();
        let mut ids = vec![];
        for i in 0..5u64 {
            let id = m.open("https://a.com", false, 0);
            m.get_mut(id).unwrap().unloaded = false;
            m.activate(id, i * 1000);
            ids.push(id);
        }
        (m, ids)
    }

    #[test]
    fn unloads_idle_background_tabs_only() {
        let (m, ids) = setup();
        // now=4500, idle limit 2000ms: tabs last active at <2500 are idle.
        // last_active: ids0=1000, ids1=2000, ids2=3000, ids3=4000, ids4 active.
        let out = unload_candidates(&m, 4500, 2000, 0);
        assert_eq!(out, vec![ids[1], ids[0]]);
    }

    #[test]
    fn caps_loaded_background_tabs() {
        let (m, ids) = setup();
        let out = unload_candidates(&m, 4500, 0, 2);
        assert_eq!(out, vec![ids[1], ids[0]]);
    }

    #[test]
    fn never_unloads_pinned_or_active() {
        let (mut m, ids) = setup();
        m.toggle_pin(ids[0]);
        let out = unload_candidates(&m, 1_000_000, 1, 0);
        assert!(!out.contains(&ids[0]));
        assert!(!out.contains(&ids[4]));
        assert_eq!(out.len(), 3);
    }
}
