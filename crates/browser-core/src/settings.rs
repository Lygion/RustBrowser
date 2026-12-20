//! User settings, stored as JSON in the data directory.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Search URL, `{}` is replaced with the query.
    pub search_url: String,
    /// Reopen last session's tabs on start (they come back unloaded, so this
    /// costs no memory until you visit them).
    pub restore_session: bool,
    /// Unload background tabs idle for this many minutes. 0 = never.
    pub unload_idle_minutes: u64,
    /// Keep at most this many background tabs loaded. 0 = no cap.
    pub max_loaded_background_tabs: usize,
    /// Accent colour for the UI (CSS colour).
    pub accent: String,
    /// "dark" or "light".
    pub theme: String,
    /// Use the GPU for page rendering (rasterization, video, canvas, WebGL).
    pub hardware_acceleration: bool,
    /// Disk space for cached sites, in MB. Revisited pages load from this
    /// cache and only re-download what changed on the server.
    pub cache_size_mb: u64,
    /// Where the site cache lives. Empty = a `cache` folder next to the
    /// browser's exe (falls back to the data folder if that isn't writable).
    pub cache_dir: String,
    /// Block ads (EasyList) and trackers (EasyPrivacy).
    pub block_ads: bool,
    /// Anti-tracking: engine tracking prevention, Global Privacy Control,
    /// and stripping tracking parameters from links.
    pub anti_tracking: bool,
    /// Engine tracking prevention level: "basic", "balanced" or "strict".
    pub tracking_prevention: String,
    /// Sites where blocking is turned off (hostnames without `www.`).
    pub blocking_off_sites: Vec<String>,
    /// Check GitHub for a new release when Rust Browser opens.
    pub check_for_updates: bool,
    /// Last version whose "what's new" was shown (set automatically).
    pub last_seen_version: String,
    /// GitHub repo to update from ("owner/name"). Empty = the one built in.
    pub update_repo: String,
    /// Shortcuts on the new-tab page: (title, url).
    pub speed_dial: Vec<(String, String)>,
    /// Privacy mode (standalone setups only): history and open tabs are not
    /// kept after the browser closes. Off by default.
    pub private_mode: bool,
    /// With privacy mode: also clear cookies and site data (signs you out of
    /// sites) when the browser closes. The site cache is kept.
    pub clear_site_data_on_close: bool,
    /// Show the bookmarks bar under the address bar (when there are bookmarks).
    pub show_bookmarks_bar: bool,
    /// Bitwarden password manager (the official extension, installed on
    /// first run). Needs a restart to turn on or off.
    pub bitwarden: bool,
    /// Ask where to save each download (Windows' Save As dialog).
    /// Check links when you point at them, and stop known phishing and
    /// malware sites.
    pub link_guard: bool,
    /// The offer to import bookmarks from other browsers was answered (or
    /// there was nothing to import).
    pub import_offered: bool,
    pub ask_download_location: bool,
    /// Where downloads go when not asking ("" = the Downloads folder).
    pub download_dir: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            search_url: "https://duckduckgo.com/?q={}".into(),
            restore_session: true,
            unload_idle_minutes: 10,
            max_loaded_background_tabs: 4,
            accent: "#4fd1c5".into(),
            hardware_acceleration: true,
            cache_size_mb: 1024,
            cache_dir: String::new(),
            check_for_updates: true,
            update_repo: String::new(),
            last_seen_version: String::new(),
            block_ads: true,
            anti_tracking: true,
            tracking_prevention: "balanced".into(),
            blocking_off_sites: Vec::new(),
            theme: "dark".into(),
            private_mode: false,
            clear_site_data_on_close: false,
            show_bookmarks_bar: true,
            bitwarden: true,
            link_guard: true,
            import_offered: false,
            ask_download_location: true,
            download_dir: String::new(),
            speed_dial: vec![
                ("GitHub".into(), "https://github.com".into()),
                ("YouTube".into(), "https://youtube.com".into()),
                ("Reddit".into(), "https://reddit.com".into()),
                ("Wikipedia".into(), "https://wikipedia.org".into()),
            ],
        }
    }
}

impl Settings {
    pub fn load(path: &std::path::Path) -> Self {
        let mut s: Self = std::fs::read(path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        // Earlier builds wrote 30 min / 6 tabs as defaults. Move untouched
        // old defaults to the leaner new ones; custom values are kept.
        if s.unload_idle_minutes == 30 && s.max_loaded_background_tabs == 6 {
            s.unload_idle_minutes = 10;
            s.max_loaded_background_tabs = 4;
        }
        s
    }

    /// Settings that the engine reads only at startup: changing them needs
    /// a restart. Returns the names of those that differ from `running`.
    pub fn restart_changes(&self, running: &Settings) -> Vec<&'static str> {
        let mut v = Vec::new();
        if self.hardware_acceleration != running.hardware_acceleration {
            v.push("hardware_acceleration");
        }
        if crate::cache::clamp_mb(self.cache_size_mb) != crate::cache::clamp_mb(running.cache_size_mb) {
            v.push("cache_size_mb");
        }
        if self.cache_dir.trim() != running.cache_dir.trim() {
            v.push("cache_dir");
        }
        if self.anti_tracking != running.anti_tracking {
            v.push("anti_tracking");
        }
        if self.tracking_prevention != running.tracking_prevention {
            v.push("tracking_prevention");
        }
        if self.bitwarden != running.bitwarden {
            v.push("bitwarden");
        }
        v
    }

    pub fn save(&self, path: &std::path::Path) -> std::io::Result<()> {
        crate::write_atomic(path, &serde_json::to_vec_pretty(self)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_json_fills_defaults() {
        let s: Settings = serde_json::from_str(r#"{"theme":"light"}"#).unwrap();
        assert_eq!(s.theme, "light");
        assert_eq!(s.unload_idle_minutes, 10);
        assert!(!s.private_mode, "privacy mode is off by default");
        assert!(s.bitwarden);
        assert!(!s.clear_site_data_on_close);
    }

    #[test]
    fn restart_changes() {
        let a = Settings::default();
        let mut b = a.clone();
        assert!(b.restart_changes(&a).is_empty());
        b.theme = "light".into();
        b.block_ads = false;
        assert!(b.restart_changes(&a).is_empty(), "live settings need no restart");
        b.hardware_acceleration = false;
        b.cache_size_mb = 2048;
        assert_eq!(b.restart_changes(&a), ["hardware_acceleration", "cache_size_mb"]);
    }
}
