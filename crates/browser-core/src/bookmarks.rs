//! Bookmarks, stored as JSON in the data directory. Kept in privacy mode
//! too: saving a bookmark is something you ask for.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Bookmark {
    pub id: u64,
    pub url: String,
    pub title: String,
    pub added_ms: u64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Bookmarks {
    items: Vec<Bookmark>,
    #[serde(default)]
    next_id: u64,
}

impl Bookmarks {
    pub fn load(path: &std::path::Path) -> Self {
        std::fs::read(path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, path: &std::path::Path) -> std::io::Result<()> {
        crate::write_atomic(path, &serde_json::to_vec_pretty(self)?)
    }

    pub fn items(&self) -> &[Bookmark] {
        &self.items
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn contains(&self, url: &str) -> bool {
        self.items.iter().any(|b| b.url == url)
    }

    /// Add `url` if it isn't bookmarked, remove it if it is. Returns true
    /// when it is now bookmarked.
    pub fn toggle(&mut self, url: &str, title: &str, now: u64) -> bool {
        if self.contains(url) {
            self.items.retain(|b| b.url != url);
            return false;
        }
        self.add(url, title, now);
        true
    }

    pub fn add(&mut self, url: &str, title: &str, now: u64) -> u64 {
        if let Some(b) = self.items.iter().find(|b| b.url == url) {
            return b.id;
        }
        self.next_id = self.next_id.max(self.items.iter().map(|b| b.id).max().unwrap_or(0)) + 1;
        let title = if title.trim().is_empty() { url } else { title.trim() };
        self.items.push(Bookmark {
            id: self.next_id,
            url: url.to_string(),
            title: title.chars().take(300).collect(),
            added_ms: now,
        });
        self.next_id
    }

    pub fn remove(&mut self, id: u64) -> bool {
        let n = self.items.len();
        self.items.retain(|b| b.id != id);
        n != self.items.len()
    }

    pub fn rename(&mut self, id: u64, title: &str) -> bool {
        match self.items.iter_mut().find(|b| b.id == id) {
            Some(b) if !title.trim().is_empty() => {
                b.title = title.trim().chars().take(300).collect();
                true
            }
            _ => false,
        }
    }

    /// Move a bookmark to position `to` (bookmarks bar order).
    pub fn move_to(&mut self, id: u64, to: usize) {
        if let Some(i) = self.items.iter().position(|b| b.id == id) {
            let b = self.items.remove(i);
            let to = to.min(self.items.len());
            self.items.insert(to, b);
        }
    }

    /// Bookmarks whose title or URL contain every word of `q`.
    pub fn search(&self, q: &str) -> Vec<&Bookmark> {
        let words: Vec<String> = q.to_lowercase().split_whitespace().map(String::from).collect();
        self.items
            .iter()
            .filter(|b| {
                let hay = format!("{} {}", b.title, b.url).to_lowercase();
                words.iter().all(|w| hay.contains(w.as_str()))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toggle_rename_move_search() {
        let mut b = Bookmarks::default();
        assert!(b.toggle("https://a.test/", "A site", 1));
        assert!(b.contains("https://a.test/"));
        let id_b = b.add("https://b.test/", "", 2);
        assert_eq!(b.items()[1].title, "https://b.test/", "untitled pages use the URL");
        assert_eq!(b.add("https://b.test/", "again", 3), id_b, "no duplicates");
        assert!(b.rename(id_b, "Bee"));
        b.move_to(id_b, 0);
        assert_eq!(b.items()[0].title, "Bee");
        assert_eq!(b.search("bee").len(), 1);
        assert!(!b.toggle("https://a.test/", "", 4));
        assert_eq!(b.items().len(), 1);
        assert!(b.remove(id_b) && b.is_empty());
        // ids stay unique after removals
        let x = b.add("https://c.test/", "C", 5);
        assert!(x > id_b);
    }
}
