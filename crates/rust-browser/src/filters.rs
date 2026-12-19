//! Ad and tracker filter lists, compiled into Brave's Rust adblock engine.
//!
//! * Lists: EasyList (ads) and EasyPrivacy (trackers), plus uBlock Origin's
//!   own lists (filters, quick fixes, privacy, unbreak), which carry the
//!   rules that stop YouTube and other in-player ads. uBlock Origin's lists
//!   are trusted to use its "trusted" scriptlets, as in uBlock Origin.
//! * Scriptlets: the small in-page scripts those rules call, assembled from
//!   uBlock Origin's source files (see `browser_core::scriptlets`) and kept
//!   in `filters/scriptlets.json`.
//! * The compiled engine is cached on disk (`filters/engine.dat`), so startup
//!   only deserializes it (a few ms) instead of parsing ~3 MB of rules.
//! * Lists refresh in a background thread daily using the OS's own
//!   `curl` (built into Windows 10 and later), so Rust Browser carries no
//!   HTTP or TLS library of its own.

use adblock::Engine;
use adblock::lists::{FilterSet, ParseOptions};
use adblock::request::Request;
use adblock::resources::{MimeType, PermissionMask, Resource, ResourceType};
use browser_core::scriptlets::Scriptlet;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

/// (file name, URL, trusted). Trusted lists may use scriptlets that need
/// trust (rewriting responses, cookies): only uBlock Origin's own lists.
pub const LISTS: &[(&str, &str, bool)] = &[
    ("easylist", "https://raw.githubusercontent.com/easylist/easylist/gh-pages/easylist.txt", false),
    ("easyprivacy", "https://raw.githubusercontent.com/easylist/easylist/gh-pages/easyprivacy.txt", false),
    ("ubo-filters", "https://raw.githubusercontent.com/uBlockOrigin/uAssets/master/filters/filters.txt", true),
    ("ubo-quick-fixes", "https://raw.githubusercontent.com/uBlockOrigin/uAssets/master/filters/quick-fixes.txt", true),
    ("ubo-privacy", "https://raw.githubusercontent.com/uBlockOrigin/uAssets/master/filters/privacy.txt", true),
    ("ubo-unbreak", "https://raw.githubusercontent.com/uBlockOrigin/uAssets/master/filters/unbreak.txt", true),
];
/// uBlock Origin's scriptlet sources (`src/js/`), starting file.
const SCRIPTLETS_BASE: &str = "https://raw.githubusercontent.com/gorhill/uBlock/master/src/js/";
const SCRIPTLETS_ENTRY: &str = "resources/scriptlets.js";
/// Permission bit for trusted scriptlets.
const TRUSTED: PermissionMask = PermissionMask::from_bits(1);
/// YouTube changes often and uBlock Origin follows within hours: refresh daily.
const MAX_AGE: Duration = Duration::from_secs(24 * 3600);

pub fn dir() -> PathBuf {
    browser_core::data_dir().join("filters")
}

fn engine_path() -> PathBuf {
    dir().join("engine.dat")
}

fn scriptlets_path() -> PathBuf {
    dir().join("scriptlets.json")
}

fn load_scriptlets() -> Vec<Scriptlet> {
    std::fs::read(scriptlets_path())
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn to_resources(list: &[Scriptlet]) -> Vec<Resource> {
    list.iter()
        .map(|s| Resource {
            name: s.name.clone(),
            aliases: s.aliases.clone(),
            kind: ResourceType::Mime(if s.name.ends_with(".fn") {
                MimeType::FnJavascript
            } else {
                MimeType::ApplicationJavascript
            }),
            content: browser_core::scriptlets::base64(s.source.as_bytes()),
            dependencies: s.dependencies.clone(),
            permission: if s.trusted { TRUSTED } else { PermissionMask::default() },
        })
        .collect()
}

pub struct Filters {
    engine: Option<Engine>,
}

impl Filters {
    /// Load the compiled engine from disk, if there is one.
    pub fn load() -> Self {
        let engine = std::fs::read(engine_path())
            .ok()
            .and_then(|b| from_bytes(&b))
            .map(|mut e| {
                e.use_resources(to_resources(&load_scriptlets()));
                e
            });
        Self { engine }
    }

    pub fn is_ready(&self) -> bool {
        self.engine.is_some()
    }

    /// Swap in a freshly compiled engine (from the update thread).
    pub fn replace(&mut self, bytes: &[u8]) {
        if let Some(mut e) = from_bytes(bytes) {
            e.use_resources(to_resources(&load_scriptlets()));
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

    /// Scriptlets this page's rules call (YouTube's ad removal, for one), to
    /// run before the page's own scripts. None when there are none.
    pub fn scriptlet_js(&self, page_url: &str) -> Option<String> {
        let engine = self.engine.as_ref()?;
        let js = engine.url_cosmetic_resources(page_url).injected_script;
        (!js.trim().is_empty()).then(|| format!("(function(){{\n{js}\n}})();"))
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
    // One rule per selector: in a combined selector list, a single selector
    // the engine doesn't understand (such as uBlock's `:has-text()`) would
    // make the browser drop the whole rule, and every ad it hides.
    let mut out = String::new();
    for sel in &selectors {
        out.push_str(sel);
        out.push_str("{display:none!important}\n");
    }
    Some(out)
}

fn from_bytes(b: &[u8]) -> Option<Engine> {
    let mut e = Engine::default();
    e.deserialize(b).ok()?;
    Some(e)
}

/// Compile list texts into a serialized engine. `true` marks a trusted list.
pub fn compile(lists: &[(String, bool)]) -> Vec<u8> {
    let mut set = FilterSet::new(false);
    for (text, trusted) in lists {
        let opts = ParseOptions {
            permissions: if *trusted { TRUSTED } else { PermissionMask::default() },
            ..Default::default()
        };
        set.add_filter_list(text.clone(), opts);
    }
    Engine::new_with_filter_set(set).serialize()
}

/// Download uBlock Origin's scriptlet sources (following imports) and
/// assemble them. Keeps the previous set if anything looks wrong.
fn update_scriptlets(dir: &std::path::Path) {
    let mut files = std::collections::HashMap::new();
    let mut queue = vec![SCRIPTLETS_ENTRY.to_string()];
    let tmp = dir.join("scriptlet.download");
    while let Some(rel) = queue.pop() {
        if files.contains_key(&rel) || files.len() > 200 {
            continue;
        }
        if !download(&format!("{SCRIPTLETS_BASE}{rel}"), &tmp) {
            return; // network trouble: keep what we have
        }
        let Ok(text) = std::fs::read_to_string(&tmp) else { return };
        for imp in browser_core::scriptlets::imports(&text) {
            if let Some(p) = browser_core::scriptlets::join(&rel, &imp) {
                queue.push(p);
            }
        }
        files.insert(rel, text);
    }
    let _ = std::fs::remove_file(&tmp);
    let list = browser_core::scriptlets::assemble(&files);
    // A sane set has well over 100 entries, including json-prune.
    if list.len() >= 50 && list.iter().any(|s| s.name == "json-prune.js")
        && let Ok(json) = serde_json::to_vec(&list)
    {
        let _ = browser_core::write_atomic(&scriptlets_path(), &json);
    }
}

pub fn needs_update() -> bool {
    if !scriptlets_path().exists() || !dir().join("ubo-quick-fixes.txt").exists() {
        return true; // first run with uBlock Origin's lists and scriptlets
    }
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
        update_scriptlets(&dir);
        let mut texts = Vec::new();
        for (name, url, trusted) in LISTS {
            let path = dir.join(format!("{name}.txt"));
            let tmp = dir.join(format!("{name}.download"));
            if download(url, &tmp) {
                let _ = std::fs::rename(&tmp, &path);
            }
            // Fall back to the last good copy if the download failed.
            if let Ok(t) = std::fs::read_to_string(&path)
                && t.len() > 1000
            {
                texts.push((t, *trusted));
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

/// Phishing and malware site lists for the link check (malware-filter,
/// CC BY-SA 4.0), each with mirrors in case one is down.
const GUARD_LISTS: &[(&str, &[&str])] = &[
    ("phishing-filter", &[
        "https://malware-filter.gitlab.io/malware-filter/phishing-filter.txt",
        "https://curbengh.github.io/phishing-filter/phishing-filter.txt",
        "https://malware-filter.pages.dev/phishing-filter.txt",
    ]),
    ("urlhaus-filter-online", &[
        "https://malware-filter.gitlab.io/malware-filter/urlhaus-filter-online.txt",
        "https://curbengh.github.io/urlhaus-filter/urlhaus-filter-online.txt",
        "https://malware-filter.pages.dev/urlhaus-filter-online.txt",
    ]),
];

/// Load the phishing / malware lists, downloading them first if they're
/// missing or a day old. Runs on a background thread.
pub fn guard_lists_in_background(done: impl FnOnce(browser_core::linkguard::Blocklist) + Send + 'static) {
    std::thread::spawn(move || {
        let dir = dir();
        let _ = std::fs::create_dir_all(&dir);
        let mut texts = Vec::new();
        for (name, urls) in GUARD_LISTS {
            let path = dir.join(format!("{name}.txt"));
            let stale = std::fs::metadata(&path)
                .and_then(|m| m.modified())
                .map(|t| SystemTime::now().duration_since(t).unwrap_or_default() > MAX_AGE)
                .unwrap_or(true);
            if stale {
                let tmp = dir.join(format!("{name}.download"));
                for url in *urls {
                    if download(url, &tmp)
                        && std::fs::metadata(&tmp).is_ok_and(|m| m.len() > 1000)
                    {
                        let _ = std::fs::rename(&tmp, &path);
                        break;
                    }
                }
                let _ = std::fs::remove_file(&tmp);
            }
            if let Ok(t) = std::fs::read_to_string(&path) {
                texts.push(t);
            }
        }
        let refs: Vec<&str> = texts.iter().map(String::as_str).collect();
        done(browser_core::linkguard::Blocklist::parse(&refs));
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
            engine: from_bytes(&compile(&[(LIST.to_string(), false)])),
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

    #[test]
    fn scriptlets_injected_for_matching_sites() {
        let list = "youtube.com##+js(json-prune, adPlacements)\nexample.com##+js(trusted-thing)\n";
        let mut e = from_bytes(&compile(&[(list.to_string(), false)])).unwrap();
        let sc = vec![
            Scriptlet {
                name: "safe-self.fn".into(),
                aliases: vec![],
                source: "function safeSelf() {\n    return {};\n}".into(),
                dependencies: vec![],
                trusted: false,
            },
            Scriptlet {
                name: "json-prune.js".into(),
                aliases: vec![],
                source: "function jsonPrune(a) {\n    safeSelf();\n}".into(),
                dependencies: vec!["safe-self.fn".into()],
                trusted: false,
            },
            Scriptlet {
                name: "trusted-thing.js".into(),
                aliases: vec![],
                source: "function trustedThing() {\n}".into(),
                dependencies: vec![],
                trusted: true,
            },
        ];
        e.use_resources(to_resources(&sc));
        let f = Filters { engine: Some(e) };
        let js = f.scriptlet_js("https://www.youtube.com/watch?v=x").unwrap();
        assert!(js.contains("function safeSelf()") && js.contains("jsonPrune(\"adPlacements\")"), "{js}");
        assert!(f.scriptlet_js("https://other.org/").is_none());
        // An untrusted list can't use a trusted scriptlet.
        assert!(f.scriptlet_js("https://example.com/").is_none());
    }

    /// Real lists: run with `RUSTBROWSER_LISTS=dir cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn real_lists_speed() {
        let d = std::env::var("RUSTBROWSER_LISTS").unwrap();
        let texts: Vec<(String, bool)> = ["easylist.txt", "easyprivacy.txt"]
            .iter()
            .map(|f| (std::fs::read_to_string(format!("{d}/{f}")).unwrap(), false))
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
