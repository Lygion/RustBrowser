//! Ad and tracker filter lists, compiled into Brave's Rust adblock engine.
//!
//! * Lists: EasyList (ads) and EasyPrivacy (trackers), the same lists uBlock
//!   Origin and Brave start from, fetched from the EasyList project's GitHub.
//! * The compiled engine is cached on disk (`filters/engine.dat`), so startup
//!   only deserializes it (a few ms) instead of parsing ~3 MB of rules.
//! * Lists refresh in a background thread every 4 days using the OS's own
//!   `curl` (built into Windows 10 and later), so Rust Browser carries no
//!   HTTP or TLS library of its own.

use adblock::Engine;
use adblock::lists::{FilterSet, ParseOptions};
use adblock::request::Request;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

pub const LISTS: &[(&str, &str)] = &[
    (
        "easylist",
        "https://raw.githubusercontent.com/easylist/easylist/gh-pages/easylist.txt",
    ),
    (
        "easyprivacy",
        "https://raw.githubusercontent.com/easylist/easylist/gh-pages/easyprivacy.txt",
    ),
];
const MAX_AGE: Duration = Duration::from_secs(4 * 24 * 3600);

pub fn dir() -> PathBuf {
    browser_core::data_dir().join("filters")
}

fn engine_path() -> PathBuf {
    dir().join("engine.dat")
}

pub struct Filters {
    engine: Option<Engine>,
}

impl Filters {
    /// Load the compiled engine from disk, if there is one.
    pub fn load() -> Self {
        let engine = std::fs::read(engine_path())
            .ok()
            .and_then(|b| from_bytes(&b));
        Self { engine }
    }

    pub fn is_ready(&self) -> bool {
        self.engine.is_some()
    }

    /// Swap in a freshly compiled engine (from the update thread).
    pub fn replace(&mut self, bytes: &[u8]) {
        if let Some(e) = from_bytes(bytes) {
            self.engine = Some(e);
        }
    }

    /// Should this request be blocked? `kind` is an adblock request type
    /// ("script", "image", "sub_frame", ...).
    pub fn should_block(&self, url: &str, page_url: &str, kind: &str) -> bool {
        let Some(engine) = &self.engine else {
            return false;
        };
        match Request::new(url, page_url, kind, "GET") {
            Ok(req) => engine.check_network_request(&req).should_block(),
            Err(_) => false,
        }
    }

    /// CSS that hides the ad boxes this site's rules name, if any.
    pub fn hide_css(&self, page_url: &str) -> Option<String> {
        let engine = self.engine.as_ref()?;
        let res = engine.url_cosmetic_resources(page_url);
        css(res.hide_selectors.into_iter().collect())
    }

    /// CSS hiding generic ad containers (`##.adsbygoogle`, `###ad-top`, ...)
    /// among the classes and ids actually present on the page.
    pub fn generic_hide_css(
        &self,
        page_url: &str,
        classes: &[String],
        ids: &[String],
    ) -> Option<String> {
        let engine = self.engine.as_ref()?;
        let res = engine.url_cosmetic_resources(page_url);
        if res.generichide {
            return None;
        }
        css(engine.hidden_class_id_selectors(classes, ids, &res.exceptions))
    }
}

fn css(mut selectors: Vec<String>) -> Option<String> {
    if selectors.is_empty() {
        return None;
    }
    selectors.sort();
    Some(format!(
        "{}{{display:none!important}}",
        selectors.join(",\n")
    ))
}

fn from_bytes(b: &[u8]) -> Option<Engine> {
    let mut e = Engine::default();
    e.deserialize(b).ok()?;
    Some(e)
}

/// Compile list texts into a serialized engine.
pub fn compile(lists: &[String]) -> Vec<u8> {
    let mut set = FilterSet::new(false);
    for text in lists {
        set.add_filter_list(text.clone(), ParseOptions::default());
    }
    Engine::new_with_filter_set(set).serialize()
}

pub fn needs_update() -> bool {
    std::fs::metadata(engine_path())
        .and_then(|m| m.modified())
        .map(|t| SystemTime::now().duration_since(t).unwrap_or_default() > MAX_AGE)
        .unwrap_or(true)
}

/// Download the lists and compile them. Runs on a background thread; calls
/// `done` with the serialized engine on success.
pub fn update_in_background(done: impl FnOnce(Vec<u8>) + Send + 'static) {
    std::thread::spawn(move || {
        let dir = dir();
        let _ = std::fs::create_dir_all(&dir);
        let mut texts = Vec::new();
        for (name, url) in LISTS {
            let path = dir.join(format!("{name}.txt"));
            let tmp = dir.join(format!("{name}.download"));
            if download(url, &tmp) {
                let _ = std::fs::rename(&tmp, &path);
            }
            // Fall back to the last good copy if the download failed.
            if let Ok(t) = std::fs::read_to_string(&path)
                && t.len() > 1000
            {
                texts.push(t);
            }
        }
        if texts.is_empty() {
            return;
        }
        let bytes = compile(&texts);
        if browser_core::write_atomic(&engine_path(), &bytes).is_ok() {
            done(bytes);
        }
    });
}

pub fn download(url: &str, to: &std::path::Path) -> bool {
    let mut cmd = std::process::Command::new("curl");
    cmd.args([
        "-sSfL",
        "--compressed",
        "--max-time",
        "300",
        "-A",
        "Rust Browser",
        "-o",
    ])
    .arg(to)
    .arg(url);
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd.status().map(|s| s.success()).unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: &str = "\
||doubleclick.net^
||ads.example.com^$third-party
@@||ads.example.com/allowed.js
example.org##.sponsored-box
##.ad-banner
news.com#@#.ad-banner
||tracker.io^$script
";

    fn filters() -> Filters {
        Filters {
            engine: from_bytes(&compile(&[LIST.to_string()])),
        }
    }

    #[test]
    fn blocks_ads_and_trackers() {
        let f = filters();
        assert!(f.should_block(
            "https://ad.doubleclick.net/x.js",
            "https://news.com/",
            "script"
        ));
        assert!(f.should_block(
            "https://ads.example.com/b.png",
            "https://news.com/",
            "image"
        ));
        assert!(f.should_block("https://tracker.io/t.js", "https://news.com/", "script"));
    }

    #[test]
    fn respects_exceptions_and_options() {
        let f = filters();
        assert!(!f.should_block(
            "https://ads.example.com/allowed.js",
            "https://news.com/",
            "script"
        ));
        // $third-party: fine on its own site.
        assert!(!f.should_block(
            "https://ads.example.com/b.png",
            "https://example.com/",
            "image"
        ));
        // $script only.
        assert!(!f.should_block("https://tracker.io/pixel.png", "https://news.com/", "image"));
        assert!(!f.should_block("https://news.com/app.js", "https://news.com/", "script"));
    }

    #[test]
    fn cosmetic_css_for_site() {
        let f = filters();
        assert!(
            f.hide_css("https://example.org/page")
                .unwrap()
                .contains(".sponsored-box")
        );
        assert!(f.hide_css("https://news.com/").is_none());
    }

    #[test]
    fn generic_css_from_page_classes() {
        let f = filters();
        let classes = vec!["ad-banner".to_string(), "article".to_string()];
        let css = f
            .generic_hide_css("https://blog.com/", &classes, &[])
            .unwrap();
        assert!(css.contains(".ad-banner") && !css.contains("article"));
        // Exception rule for news.com.
        assert!(
            f.generic_hide_css("https://news.com/", &classes, &[])
                .is_none()
        );
    }

    /// Real lists: run with `RUSTBROWSER_LISTS=dir cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn real_lists_speed() {
        let d = std::env::var("RUSTBROWSER_LISTS").unwrap();
        let texts: Vec<String> = ["easylist.txt", "easyprivacy.txt"]
            .iter()
            .map(|f| std::fs::read_to_string(format!("{d}/{f}")).unwrap())
            .collect();
        let t = std::time::Instant::now();
        let bytes = compile(&texts);
        println!(
            "compile: {:?}, engine.dat: {} KB",
            t.elapsed(),
            bytes.len() / 1024
        );
        let t = std::time::Instant::now();
        let f = Filters {
            engine: from_bytes(&bytes),
        };
        println!("load from disk: {:?}", t.elapsed());
        let urls = [
            (
                "https://securepubads.g.doubleclick.net/tag/js/gpt.js",
                "script",
            ),
            ("https://www.google-analytics.com/analytics.js", "script"),
            ("https://connect.facebook.net/en_US/fbevents.js", "script"),
            (
                "https://cdn.jsdelivr.net/npm/vue@3/dist/vue.global.js",
                "script",
            ),
            ("https://i.ytimg.com/vi/abc/hqdefault.jpg", "image"),
        ];
        let t = std::time::Instant::now();
        let mut blocked = 0;
        for _ in 0..2000 {
            for (u, k) in urls {
                blocked += f.should_block(u, "https://www.example-news.com/article", k) as u32;
            }
        }
        println!(
            "per check: {:?}, blocked {} of 5",
            t.elapsed() / 10_000,
            blocked / 2000
        );
        assert_eq!(blocked / 2000, 3);
    }
}
