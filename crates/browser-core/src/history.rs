//! Browsing history, kept small and in memory, used by the quick switcher.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Entry {
    pub url: String,
    pub title: String,
    pub visits: u32,
    pub last_ms: u64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct History {
    entries: Vec<Entry>,
}

const MAX_ENTRIES: usize = 5000;

impl History {
    pub fn visit(&mut self, url: &str, now: u64) {
        if url.starts_with("rustbrowser:") || url.starts_with("about:") || url.starts_with("data:") {
            return;
        }
        if let Some(e) = self.entries.iter_mut().find(|e| e.url == url) {
            e.visits += 1;
            e.last_ms = now;
            return;
        }
        if self.entries.len() >= MAX_ENTRIES {
            // Drop the stalest entry.
            if let Some(i) = self.entries.iter().enumerate().min_by_key(|(_, e)| e.last_ms).map(|(i, _)| i) {
                self.entries.swap_remove(i);
            }
        }
        self.entries.push(Entry { url: url.into(), title: String::new(), visits: 1, last_ms: now });
    }

    pub fn set_title(&mut self, url: &str, title: &str) {
        if let Some(e) = self.entries.iter_mut().find(|e| e.url == url) {
            e.title = title.to_string();
        }
    }

    /// Best matches for a query: every word must appear in the URL or title.
    /// Ranked by visit count and recency.
    pub fn search(&self, query: &str, limit: usize, now: u64) -> Vec<&Entry> {
        let words: Vec<String> = query.to_lowercase().split_whitespace().map(String::from).collect();
        let mut hits: Vec<(&Entry, f64)> = self
            .entries
            .iter()
            .filter(|e| {
                let hay = format!("{} {}", e.url, e.title).to_lowercase();
                words.iter().all(|w| hay.contains(w.as_str()))
            })
            .map(|e| {
                let age_days = now.saturating_sub(e.last_ms) as f64 / 86_400_000.0;
                (e, e.visits as f64 / (1.0 + age_days))
            })
            .collect();
        hits.sort_by(|a, b| b.1.total_cmp(&a.1));
        hits.into_iter().take(limit).map(|(e, _)| e).collect()
    }

    /// For the History page: most recently visited first, optionally
    /// filtered by words matched against URL and title.
    pub fn recent(&self, query: &str, limit: usize) -> Vec<&Entry> {
        let words: Vec<String> = query.to_lowercase().split_whitespace().map(String::from).collect();
        let mut hits: Vec<&Entry> = self
            .entries
            .iter()
            .filter(|e| {
                let hay = format!("{} {}", e.url, e.title).to_lowercase();
                words.iter().all(|w| hay.contains(w.as_str()))
            })
            .collect();
        hits.sort_by_key(|e| std::cmp::Reverse(e.last_ms));
        hits.truncate(limit);
        hits
    }

    /// Forget one page.
    pub fn remove(&mut self, url: &str) -> bool {
        let n = self.entries.len();
        self.entries.retain(|e| e.url != url);
        self.entries.len() != n
    }

    /// Your most visited sites, for the new-tab shortcuts: (name, address
    /// of the site's home page), most visits first. A site needs two visits.
    pub fn top_sites(&self, n: usize) -> Vec<(String, String)> {
        use std::collections::HashMap;
        // host -> (visits, scheme, home page title)
        let mut sites: HashMap<String, (u32, String, String)> = HashMap::new();
        for e in &self.entries {
            let Some((scheme, rest)) = e.url.split_once("://") else { continue };
            if scheme != "https" && scheme != "http" {
                continue;
            }
            let host = rest.split(['/', '?', '#']).next().unwrap_or("").to_ascii_lowercase();
            let host = host.strip_prefix("www.").unwrap_or(&host).to_string();
            if host.is_empty() || host.contains('@') {
                continue;
            }
            let path = &rest[rest.find('/').unwrap_or(rest.len())..];
            let s = sites.entry(host).or_insert((0, scheme.to_string(), String::new()));
            s.0 += e.visits;
            if (path.is_empty() || path == "/") && !e.title.trim().is_empty() {
                s.2 = e.title.trim().to_string();
            }
        }
        let mut list: Vec<_> = sites.into_iter().filter(|(_, s)| s.0 >= 2).collect();
        list.sort_by(|a, b| b.1.0.cmp(&a.1.0).then_with(|| a.0.cmp(&b.0)));
        list.into_iter()
            .take(n)
            .map(|(host, (_, scheme, title))| {
                let name = if title.is_empty() || title.chars().count() > 28 { site_name(&host) } else { title };
                (name, format!("{scheme}://{host}/"))
            })
            .collect()
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    pub fn load(path: &std::path::Path) -> Self {
        std::fs::read(path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, path: &std::path::Path) -> std::io::Result<()> {
        crate::write_atomic(path, &serde_json::to_vec(self)?)
    }
}

/// "kanban.lucidrainstudios.com" -> "Lucidrainstudios", "github.com" -> "Github".
fn site_name(host: &str) -> String {
    let labels: Vec<&str> = host.split('.').collect();
    let main = match labels.len() {
        0 | 1 => host,
        n if n >= 3 && labels[n - 2].len() <= 3 && labels[n - 1].len() == 2 => labels[n - 3], // example.co.za
        n => labels[n - 2],
    };
    let mut c = main.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recent_and_remove() {
        let mut h = History::default();
        h.visit("https://a.test/", 1);
        h.visit("https://b.test/", 3);
        h.visit("https://a.test/", 5);
        h.set_title("https://b.test/", "Bee page");
        let r: Vec<&str> = h.recent("", 10).iter().map(|e| e.url.as_str()).collect();
        assert_eq!(r, ["https://a.test/", "https://b.test/"]);
        assert_eq!(h.recent("bee", 10).len(), 1);
        assert!(h.remove("https://a.test/"));
        assert!(!h.remove("https://a.test/"));
        assert_eq!(h.recent("", 10).len(), 1);
    }

    #[test]
    fn ranks_frequent_and_recent() {
        let mut h = History::default();
        h.visit("https://github.com/rust-lang", 0);
        h.visit("https://github.com/rust-lang", 0);
        h.visit("https://github.com/other", 0);
        h.set_title("https://github.com/other", "Rust stuff");
        let r = h.search("rust", 10, 0);
        assert_eq!(r.len(), 2);
        assert_eq!(r[0].url, "https://github.com/rust-lang");
        assert!(h.search("rust nothing", 10, 0).is_empty());
    }

    #[test]
    fn ignores_internal_pages() {
        let mut h = History::default();
        h.visit("rustbrowser://newtab", 0);
        h.visit("about:blank", 0);
        assert!(h.search("", 10, 0).is_empty());
    }

    #[test]
    fn top_sites_by_visits() {
        let mut h = History::default();
        for _ in 0..3 {
            h.visit("https://kanban.lucidrainstudios.com/cards/1", 0);
        }
        h.visit("https://www.github.com/", 0);
        h.set_title("https://www.github.com/", "GitHub");
        h.visit("https://github.com/x/y", 0);
        h.visit("https://once.com/", 0);
        let top = h.top_sites(8);
        assert_eq!(top[0], ("Lucidrainstudios".into(), "https://kanban.lucidrainstudios.com/".into()));
        assert_eq!(top[1], ("GitHub".into(), "https://github.com/".into()));
        assert_eq!(top.len(), 2, "one visit isn't enough");
        assert_eq!(site_name("shop.example.co.za"), "Example");
    }
}
