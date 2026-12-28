//! Rust Browser: a fast, lean, keyboard-driven browser.
//!
//! Architecture: one native window (tao), one small webview for the browser
//! UI (tab strip, address bar, quick switcher) and one webview per *loaded*
//! tab, all rendered by Windows' own WebView2 engine through wry. Rust Browser
//! ships no engine of its own, so the binary is a few MB and the engine is
//! shared with, and kept patched by, Windows.
//!
//! Rust Browser is Windows-only.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(not(target_os = "windows"))]
compile_error!(
    "Rust Browser is Windows-only. Build it for a Windows target (x86_64-pc-windows-msvc or x86_64-pc-windows-gnu)."
);

mod default_browser;
mod filters;
mod downloads;
mod host;
mod panel;
mod passwords;
mod perms;
mod shield;
mod updater;

use browser_core::{
    History, NEWTAB_URL, Settings, Tab, TabId, TabManager, now_ms, resolve_input, unload_candidates,
};
use host::Host;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use tao::{
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy, EventLoopWindowTarget},
    window::{Fullscreen, WindowBuilder},
};
use wry::{NewWindowResponse, PageLoadEvent, Rect, WebContext, WebView, WebViewBuilder};

/// Height of the browser bar (tab strip + toolbar), in logical pixels.
const BAR_H: f64 = 80.0;
/// Extra height of the bookmarks bar, when shown.
const BM_BAR_H: f64 = 30.0;
/// How often the background memory check runs.
const TICK: Duration = Duration::from_secs(20);
/// How long an unused spare webview is kept.
const SPARE_IDLE: Duration = Duration::from_secs(60);
/// How often updates are looked for while the browser runs.
const UPDATE_EVERY: Duration = Duration::from_secs(3600);
const ZOOM_STEPS: [f64; 13] = [
    0.5, 0.67, 0.75, 0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0,
];

const KEYMAP_JS: &str = include_str!("../ui/keymap.js");
const INJECT_JS: &str = include_str!("../ui/inject.js");
const CHROME_HTML: &str = include_str!("../ui/chrome.html");
const NEWTAB_HTML: &str = include_str!("../ui/newtab.html");
const OPTIONS_HTML: &str = include_str!("../ui/options.html");
/// The Options page (all settings in one place).
const OPTIONS_URL: &str = "rustbrowser://options";
const HISTORY_HTML: &str = include_str!("../ui/history.html");
/// The History page.
const HISTORY_URL: &str = "rustbrowser://history";
const BOOKMARKS_HTML: &str = include_str!("../ui/bookmarks.html");
/// Drop-down menus (tab islands, tab right-click) drawn over the page.
const MENU_HTML: &str = include_str!("../ui/menu.html");
/// Shown instead of a known phishing or malware site.
const GUARD_HTML: &str = include_str!("../ui/guard.html");
const MENU_W: f64 = 300.0;
/// The Bookmarks page.
const BOOKMARKS_URL: &str = "rustbrowser://bookmarks";

/// "12.3 MB"
fn human_size(b: u64) -> String {
    let (v, u) = match b {
        b if b >= 1 << 30 => (b as f64 / (1u64 << 30) as f64, "GB"),
        b if b >= 1 << 20 => (b as f64 / (1u64 << 20) as f64, "MB"),
        b if b >= 1 << 10 => (b as f64 / 1024.0, "KB"),
        b => (b as f64, "B"),
    };
    if u == "B" { format!("{b} B") } else { format!("{v:.1} {u}") }
}

/// Other browsers on this PC that have bookmarks.
fn detect_imports() -> Vec<browser_core::import::Source> {
    let env = |k: &str| std::env::var_os(k).map(PathBuf::from).unwrap_or_default();
    browser_core::import::detect(&env("LOCALAPPDATA"), &env("APPDATA"))
}

/// Put the page's song or video back at `t` seconds once the player is
/// ready, paused (it was paused when the tab went to sleep: playing tabs
/// are never put to sleep).
fn resume_media_js(t: f64) -> String {
    format!(
        "(function(){{var t={t},n=0;function go(){{var m=[].slice.call(document.querySelectorAll('video,audio')).find(function(x){{return x.duration>t}});\
if(m){{m.currentTime=t;m.pause();var k=0,h=setInterval(function(){{if(!m.paused&&!(navigator.userActivation&&navigator.userActivation.hasBeenActive))m.pause();if(++k>6)clearInterval(h)}},500);return}}if(++n<60)setTimeout(go,500)}}go()}})()"
    )
}

/// The page shown instead of a known phishing or malware site.
fn guard_page(url: &str) -> String {
    let host = browser_core::prewarm::clean_host(url).unwrap_or_default();
    GUARD_HTML
        .replace("__HOST__", &html_escape(&host))
        .replace("__URL__", &html_escape(url))
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&#39;")
}

fn is_blank(url: &str) -> bool {
    url.is_empty() || url == "about:blank"
}

/// A tab's name in menus.
fn tab_label(t: &Tab) -> String {
    match t.url.as_str() {
        OPTIONS_URL => "Options".into(),
        HISTORY_URL => "History".into(),
        BOOKMARKS_URL => "Bookmarks".into(),
        NEWTAB_URL => "New Tab".into(),
        _ if !t.title.is_empty() => t.title.clone(),
        u => u.to_string(),
    }
}

/// Messages from the browser's own pages come from inline HTML, never from
/// a web, file or extension address.
fn is_own_page_source(src: &str) -> bool {
    let s = src.to_ascii_lowercase();
    !["http:", "https:", "file:", "chrome-extension:", "ws:", "wss:", "blob:", "ftp:"]
        .iter()
        .any(|p| s.starts_with(p))
}

/// Pages the browser draws itself (no network, URL kept in the address bar).
fn is_internal(url: &str) -> bool {
    url == NEWTAB_URL || url == OPTIONS_URL || url == HISTORY_URL || url == BOOKMARKS_URL
}
const CHANGELOG_MD: &str = include_str!("../../../CHANGELOG.md");

/// Events delivered to the main thread.
#[derive(Debug)]
pub enum Ev {
    /// JSON message from the browser UI webview.
    Chrome(usize, String),
    /// Something happened in a tab's webview.
    Page(TabId, PageEv),
    /// Periodic housekeeping (unload idle tabs, persist state).
    Tick,
    /// Bytes currently used by the site cache (measured off the main thread).
    CacheUsage(u64),
    /// Saved site permissions, for the site panel (site, x) or Options (None).
    PermList(Vec<perms::Saved>, Option<(String, f64)>),
    /// Forget saved permissions (site or "" for all, kind or "" for all).
    PermReset(Vec<perms::Saved>, String, String),
    /// Saved permissions changed: refresh the Options list.
    PermRefresh,
    /// Freshly compiled ad/tracker filters (serialized engine).
    FiltersUpdated(Vec<u8>),
    /// Shield blocked a request in this tab.
    Blocked(TabId),
    /// Make sure the window is visible.
    Show,
    /// Result of an update check (`manual` = the user asked).
    UpdateChecked {
        result: Result<Option<browser_core::update::Available>, String>,
        manual: bool,
    },
    /// The new version was installed; restart into it.
    UpdateInstalled(Result<(), String>),
    /// Bitwarden was downloaded (or failed to).
    BitwardenDownloaded(Result<(), String>),
    /// Bitwarden was added to the engine profile: its extension id.
    BitwardenReady(Result<String, String>),
    /// Make a spare webview for the next tab.
    MakeSpare,
    /// Something happened to a download.
    Download(downloads::DlEv),
    /// Check on downloads in progress (their tab may be gone).
    DlPoll,
    PanelCheck,
    /// A page loaded ahead of time wasn't opened: drop it (generation).
    PrerenderExpired(u64),
    /// Show the latest blocked-request count in the toolbar.
    FlushBlocked,
    /// Add Bitwarden (shortly after startup).
    BitwardenStart,
    /// Close the Bitwarden pop-up or a drop-down menu.
    PopupClose,
    /// A choice in a drop-down menu: (sender address, message).
    Menu(String, String),
    /// The Bitwarden pop-up opened a link: show it in a tab.
    PopupLink(String),
    /// A page still loading this long after it started: check for a stuck
    /// service worker (tab, load number).
    LoadWatch(TabId, u64),
    /// Stop the service workers of this tab that are still stuck starting.
    SwCheck(TabId),
    /// A tab woken early (pointer on it) wasn't opened: let it sleep again.
    PrewakeExpired(TabId),
    /// The phishing and malware site lists for the link check.
    GuardList(browser_core::linkguard::Blocklist),
    /// Rust Browser was started again (a link from another app, the taskbar
    /// icon): open these in tabs and bring the window forward.
    OpenUrls(Vec<String>),
}

#[derive(Debug)]
pub enum PageEv {
    /// The page's navigation turned into a download.
    Downloading,
    /// A message from the page: (address of the page that sent it, body).
    Ipc(String, String),
    /// A browser keyboard shortcut pressed while the page had focus.
    Shortcut(&'static str),
    Title(String),
    Load {
        started: bool,
        url: String,
    },
    NewWindow(String),
    /// Load this URL instead (tracking parameters removed).
    Redirect(String),
    /// The address changed without a page load (single-page sites,
    /// #links, back/forward within a page). `true` = the page changed it
    /// itself, with no page load.
    Url(String, bool),
    /// The page started (true) or stopped playing sound.
    Audio(bool),
    /// The page asks for a permission (camera, microphone...).
    Perm(perms::Request),
    /// Opening a known phishing or malware site was stopped.
    Dangerous(String),
}

#[derive(Serialize, Deserialize, Default)]
struct Session {
    tabs: Vec<Tab>,
    active: usize,
    #[serde(default)]
    islands: Vec<browser_core::tabs::Island>,
    /// Other windows' tabs (a tab dragged out opens a window of its own).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    windows: Vec<Session>,
}

impl Session {
    fn of(tabs: &TabManager) -> Session {
        let list = tabs.session();
        let active = list.iter().position(|t| Some(t.id) == tabs.active_id()).unwrap_or(0);
        Session { tabs: list, active, islands: tabs.islands().to_vec(), windows: Vec::new() }
    }
}

/// What belongs to one browser window. The window being worked on lives in
/// App's own fields; the others wait here and are swapped in when one of
/// their events comes in (see App::focus_win).
struct WinState {
    host: Host,
    chrome: WebView,
    chrome_ready: bool,
    views: HashMap<TabId, WebView>,
    tabs: TabManager,
    size: (f64, f64),
    palette_open: bool,
    fullscreen: bool,
    was_maximized: bool,
    bw_popup: Option<WebView>,
    menu: Option<Menu>,
    bg_click: Option<(TabId, std::time::Instant)>,
    bg_last: Option<(Option<TabId>, TabId)>,
    perm_prompt: Option<(TabId, String, Vec<u64>, Vec<&'static str>)>,
    perm_queue: Vec<(TabId, perms::Request)>,
    site_origin: Option<String>,
    spare: Option<(WebView, std::rc::Rc<std::cell::Cell<TabId>>)>,
    spare_pending: bool,
    prerender: Option<Prerender>,
}

/// Tab ids of window `n` start at n << 32, so they're unique across windows.
fn id_base(n: usize) -> TabId {
    (n as TabId) << 32
}

/// The toolbar webview of a window (`win` tags its messages).
fn make_chrome(
    host: &Host,
    ctx: &mut WebContext,
    proxy: &EventLoopProxy<Ev>,
    engine: &host::EngineOptions,
    theme: &str,
    (width, bar_h): (f64, f64),
    win: usize,
) -> wry::Result<WebView> {
    let p = proxy.clone();
    let b = WebViewBuilder::new_with_web_context(ctx)
        .with_html(CHROME_HTML.replace("__KEYMAP__", KEYMAP_JS))
        .with_bounds(rect(0.0, 0.0, width, bar_h))
        .with_background_color(bg_color(theme))
        .with_hotkeys_zoom(false)
        // The toolbar is our own inline page: it never navigates away,
        // and only it may send toolbar messages.
        .with_navigation_handler(|url| is_own_page_source(&url))
        .with_ipc_handler(move |r| {
            if is_own_page_source(&r.uri().to_string()) {
                let _ = p.send_event(Ev::Chrome(win, r.into_body()));
            }
        });
    host.build(host::platform_builder(b, engine))
}

struct Paths {
    settings: PathBuf,
    session: PathBuf,
    history: PathBuf,
    bookmarks: PathBuf,
    window: PathBuf,
}

struct App {
    host: Host,
    ctx: WebContext,
    proxy: EventLoopProxy<Ev>,
    chrome: WebView,
    chrome_ready: bool,
    views: HashMap<TabId, WebView>,
    tabs: TabManager,
    history: History,
    settings: Settings,
    paths: Paths,
    /// Window size in logical pixels.
    size: (f64, f64),
    palette_open: bool,
    fullscreen: bool,
    dirty: bool,
    engine: host::EngineOptions,
    /// Bumped on every history change; prediction list is re-sent when it moves.
    history_rev: u64,
    sent_rev: u64,
    /// Set by commands that need the event loop to exit (true = relaunch).
    exit: Option<bool>,
    shield: shield::SharedShield,
    last_filter_check: std::time::Instant,
    /// Tabs whose page is currently suspended by the engine.
    suspended: std::collections::HashSet<TabId>,
    /// Path of the running exe as launched (it is renamed during an update).
    exe: PathBuf,
    update: Option<browser_core::update::Available>,
    /// "available" | "installing" | "error: ..." (shown in the toolbar).
    update_state: String,
    /// Show "What's new" once the UI is ready (first start after an update).
    whats_new_pending: bool,
    /// The version that was running before this update.
    whats_new_from: String,
    bookmarks: browser_core::bookmarks::Bookmarks,
    /// Standalone / client / server, from the installer's mode.json.
    fleet: browser_core::fleet::FleetConfig,
    /// Client mode: sends visited pages to the server.
    reporter: Option<browser_core::fleet::Reporter>,
    /// Settings as they were at startup (for "restart to apply").
    running_settings: Settings,
    /// Site cache size on disk, once measured.
    cache_used: Option<u64>,
    /// Last maximized state sent to the UI (to swap the restore icon).
    was_maximized: bool,
    /// Resolves predicted sites' addresses ahead of navigation.
    prewarm: browser_core::prewarm::Prewarmer,
    /// Bitwarden's extension id once it is running.
    bw_id: Option<String>,
    /// "" | "installing" | "ready" | "error: ..." (shown on its button).
    bw_status: String,
    /// The Bitwarden pop-up under its toolbar button, while open.
    bw_popup: Option<WebView>,
    /// A look at the open Bitwarden panels is already on its way.
    panel_watch: bool,
    /// An open drop-down menu (tab island or tab right-click) and its spot.
    menu: Option<Menu>,
    /// A middle-click / Ctrl+click on a link in this tab, and when.
    bg_click: Option<(TabId, std::time::Instant)>,
    /// The last background tab opened, and from which tab.
    bg_last: Option<(Option<TabId>, TabId)>,
    /// Tabs whose first page is still loading (retried once if it comes up blank).
    first_load: std::collections::HashSet<TabId>,
    /// Tabs woken from sleep whose song or video should jump back to where it was.
    resume_media: HashMap<TabId, f64>,
    /// Pages loading now (tab -> load number), to catch ones that hang.
    load_watch: HashMap<TabId, u64>,
    /// Tabs woken early because the pointer is on them (value: it had been
    /// unloaded, rather than only resting).
    prewoken: HashMap<TabId, bool>,
    /// Other browsers' bookmarks found on this PC (for importing).
    import_sources: Vec<browser_core::import::Source>,
    /// Open the import panel when the Bookmarks page next loads.
    bm_open_import: std::cell::Cell<bool>,
    /// The permission prompt on screen: tab, site, held requests, kinds.
    dl_polling: bool,
    perm_prompt: Option<(TabId, String, Vec<u64>, Vec<&'static str>)>,
    /// The window in App's own fields, and the other windows.
    cur: usize,
    others: Vec<(usize, WinState)>,
    next_win: usize,
    win_ids: HashMap<tao::window::WindowId, usize>,
    /// A tab dragged off the tab strip: (tab, screen x, screen y).
    tear: Option<(TabId, f64, f64)>,
    /// Requests waiting for that prompt to be answered.
    perm_queue: Vec<(TabId, perms::Request)>,
    /// The site the site panel is about.
    site_origin: Option<String>,
    load_gen: u64,
    sw_watch: HashMap<TabId, host::SwWatch>,
    /// The window's normal (not maximized) spot and size, saved on close.
    placement: Option<browser_core::placement::Placement>,
    placement_dirty: bool,
    blocked_flush_pending: bool,
    /// A ready, hidden webview for the next tab, and its tab slot.
    spare: Option<(WebView, std::rc::Rc<std::cell::Cell<TabId>>)>,
    spare_pending: bool,
    /// A frequent site the spare webview is loading ahead of time, while
    /// you type it in a new tab: (address, generation, finished loading, title).
    prerender: Option<Prerender>,
    prerender_gen: u64,
    /// When the spare webview was made (it's dropped if it sits unused).
    spare_since: Instant,
    /// Tabs showing the blocked-site warning, with the address that was stopped.
    guard_pages: HashMap<TabId, String>,
    /// When the phishing and malware lists were last loaded.
    guard_loaded: Instant,
    /// When updates were last looked for.
    last_update_check: Instant,
    /// Recent downloads, newest first.
    downloads: Vec<Download>,
    /// Download settings, shared with every tab's download hook.
    dl_policy: std::rc::Rc<std::cell::RefCell<(bool, String)>>,
}

struct Download {
    key: u64,
    url: String,
    path: PathBuf,
    received: u64,
    total: u64,
    /// "progress" | "done" | "failed"
    state: &'static str,
}

struct Prerender {
    url: String,
    generation: u64,
    loaded: bool,
    title: String,
}

/// An open drop-down menu and what it is about.
struct Menu {
    view: WebView,
    x: f64,
    y: f64,
    w: f64,
    island: Option<browser_core::tabs::IslandId>,
    tab: Option<TabId>,
}

fn rect(x: f64, y: f64, w: f64, h: f64) -> Rect {
    Rect {
        position: wry::dpi::LogicalPosition::new(x, y).into(),
        size: wry::dpi::LogicalSize::new(w.max(1.0), h.max(1.0)).into(),
    }
}

fn bg_color(theme: &str) -> (u8, u8, u8, u8) {
    if theme == "light" {
        (245, 246, 248, 255)
    } else if theme == "glass" {
        (24, 25, 29, 255)
    } else if theme == "glass-color" {
        (17, 20, 43, 255)
    } else {
        (15, 17, 21, 255)
    }
}

impl App {
    // ---------------------------------------------------------------- layout

    fn content_rect(&self) -> Rect {
        let (w, h) = self.size;
        if self.fullscreen {
            rect(0.0, 0.0, w, h)
        } else {
            let bar = self.bar_h();
            rect(0.0, bar, w, h - bar)
        }
    }

    fn layout(&self) {
        let (w, h) = self.size;
        let chrome_h = if self.palette_open { h } else { self.bar_h() };
        let _ = self.chrome.set_bounds(rect(0.0, 0.0, w, chrome_h));
        let _ = self
            .chrome
            .set_visible(self.palette_open || !self.fullscreen);
        if let Some(v) = self.active_view() {
            let _ = v.set_bounds(self.content_rect());
            // The quick switcher is drawn by the UI webview, which sits under
            // the page webview, so the page is hidden while it is open.
            let _ = v.set_visible(!self.palette_open);
        }
        if let Some(p) = &self.bw_popup {
            let _ = p.set_bounds(self.popup_rect());
        }

    }

    fn active_view(&self) -> Option<&WebView> {
        self.tabs.active_id().and_then(|id| self.views.get(&id))
    }

    // ------------------------------------------------------------ webviews

    fn newtab_html(&self) -> String {
        let accent = self.safe_accent();
        // First run: offer to bring bookmarks over from other browsers.
        let offer: Option<Value> = (!self.settings.import_offered && !self.import_sources.is_empty()).then(|| {
            let names: Vec<&str> = self.import_sources.iter().map(|s| s.name.as_str()).take(3).collect();
            json!({ "names": names, "count": self.import_sources.iter().map(|s| s.count).max().unwrap_or(0) })
        });
        let cfg = json!({ "theme": self.settings.theme, "dial": self.speed_dial(), "import": offer });
        // `</` can't appear inside the inline script.
        let cfg = cfg.to_string().replace("</", "<\\/");
        NEWTAB_HTML
            .replace("__ACCENT__", &accent)
            .replace("__CONFIG__", &cfg)
    }

    /// New-tab shortcuts: your most visited sites, topped up with the
    /// defaults. Privacy mode keeps the defaults (history is forgotten).
    fn speed_dial(&self) -> Vec<(String, String)> {
        if self.private() {
            return self.settings.speed_dial.clone();
        }
        let mut dial = self.history.top_sites(8);
        let host = |u: &str| browser_core::prewarm::clean_host(u).unwrap_or_default();
        for (t, u) in &self.settings.speed_dial {
            if dial.len() >= 8 {
                break;
            }
            if !dial.iter().any(|(_, d)| host(d) == host(u)) {
                dial.push((t.clone(), u.clone()));
            }
        }
        dial
    }

    fn internal_html(&self, url: &str) -> Option<String> {
        match url {
            NEWTAB_URL => Some(self.newtab_html()),
            OPTIONS_URL => {
                let cfg = self.options_state().to_string().replace("</", "<\\/");
                Some(OPTIONS_HTML.replace("__ACCENT__", &self.safe_accent()).replace("__CONFIG__", &cfg))
            }
            BOOKMARKS_URL => {
                let cfg = json!({ "theme": self.settings.theme, "openImport": self.bm_open_import.replace(false) });
                Some(BOOKMARKS_HTML.replace("__ACCENT__", &self.safe_accent()).replace("__CONFIG__", &cfg.to_string()))
            }
            HISTORY_URL => {
                let cfg = json!({ "theme": self.settings.theme, "private": self.private() });
                Some(HISTORY_HTML.replace("__ACCENT__", &self.safe_accent()).replace("__CONFIG__", &cfg.to_string()))
            }
            _ => None,
        }
    }

    fn bar_h(&self) -> f64 {
        if self.bm_bar_visible() { BAR_H + BM_BAR_H } else { BAR_H }
    }

    fn bm_bar_visible(&self) -> bool {
        self.settings.show_bookmarks_bar && !self.bookmarks.is_empty() && !self.fullscreen
    }

    /// After any bookmark change: save, resize for the bar, redraw.
    fn bookmarks_changed(&mut self) {
        let _ = self.bookmarks.save(&self.paths.bookmarks);
        self.layout();
        self.render();
        for t in self.tabs.tabs() {
            if t.url == BOOKMARKS_URL {
                self.send_bookmarks(t.id, "");
            }
        }
    }

    fn send_bookmarks(&self, id: TabId, q: &str) {
        let rows: Vec<Value> = self
            .bookmarks
            .search(q)
            .into_iter()
            .map(|b| json!({ "id": b.id, "url": b.url, "title": b.title, "added_ms": b.added_ms }))
            .collect();
        if let Some(v) = self.views.get(&id) {
            let s = Value::Array(rows).to_string().replace("</", "<\\/");
            let _ = v.evaluate_script(&format!("window.BM && BM.show({s})"));
        }
    }

    /// Open the Bookmarks page with the import panel showing.
    fn open_import(&mut self) {
        if let Some(t) = self.tabs.tabs().iter().find(|t| t.url == BOOKMARKS_URL).map(|t| t.id) {
            self.activate(t);
            if let Some(v) = self.views.get(&t) {
                let _ = v.evaluate_script("typeof openImport==='function'&&openImport()");
            }
        } else {
            self.bm_open_import.set(true);
            self.open_internal(BOOKMARKS_URL);
        }
    }

    /// Add another browser's bookmarks (skipping ones already here) and
    /// tell the Bookmarks page how it went.
    fn import_bookmarks(&mut self, page: TabId, src: &browser_core::import::Source) {
        let (added, total, err) = match browser_core::import::read(src) {
            Ok(list) => {
                let before = self.bookmarks.items().len();
                let now = now_ms();
                for (url, title) in &list {
                    self.bookmarks.add(url, title, now);
                }
                (self.bookmarks.items().len() - before, list.len(), String::new())
            }
            Err(e) => (0, 0, e),
        };
        log(&format!("imported {added} of {total} bookmarks from {}", src.name));
        if added > 0 {
            self.bookmarks_changed();
        }
        if err.is_empty() {
            self.settings.import_offered = true;
            let _ = self.settings.save(&self.paths.settings);
        }
        if let Some(v) = self.views.get(&page) {
            let _ = v.evaluate_script(&format!("window.BM && BM.imported({},{added},{total},{})", json!(src.name), json!(err)));
        }
    }

    /// Ctrl+D / the star: bookmark the current page, or remove it.
    fn toggle_bookmark(&mut self) {
        let Some(t) = self.tabs.active() else { return };
        if !(t.url.starts_with("http") || t.url.starts_with("file:")) {
            return;
        }
        let (url, title) = (t.url.clone(), t.title.clone());
        self.bookmarks.toggle(&url, &title, now_ms());
        self.bookmarks_changed();
    }

    /// Open a URL from the bookmarks bar/page: here, or in a new tab.
    fn open_from(&mut self, here: Option<TabId>, url: &str, new_tab: bool) {
        if !(url.starts_with("http") || url.starts_with("file:")) {
            return;
        }
        match here {
            Some(id) if !new_tab => self.navigate(id, url),
            // Ctrl+click / middle-click: open behind the current tab.
            Some(_) => self.open_background(url),
            None => {
                self.new_tab(url, true);
            }
        }
    }

    /// Open a tab next to the current one without switching to it. It
    /// stays asleep (no page loaded, no memory used) until you click it.
    fn open_background(&mut self, url: &str) {
        let opener = self.tabs.active_id();
        let id = self.tabs.open(url, true, now_ms());
        // Several links opened from the same page line up in click order.
        if let Some((from, last)) = self.bg_last
            && from == opener
            && let Some(i) = self.tabs.tabs().iter().position(|t| t.id == last)
        {
            // (`i` already counts the new tab, which sits before `last`.)
            self.tabs.move_to(id, i);
        }
        self.bg_last = Some((opener, id));
        self.enforce_memory_policy();
        self.dirty = true;
        self.render();
    }

    /// The History page's list (most recent first).
    fn send_history(&self, id: TabId, q: &str) {
        let rows: Vec<Value> = self
            .history
            .recent(q, 2000)
            .into_iter()
            .map(|e| json!({ "url": e.url, "title": e.title, "visits": e.visits, "last_ms": e.last_ms }))
            .collect();
        if let Some(v) = self.views.get(&id) {
            let s = Value::Array(rows).to_string().replace("</", "<\\/");
            let _ = v.evaluate_script(&format!("window.HIST && HIST.show({s})"));
        }
    }

    /// Bug report / suggestion: open a pre-filled GitHub issue in a new tab.
    fn feedback(&mut self, kind: &str, title: &str, text: &str, with_details: bool) {
        let repo = if self.settings.update_repo.trim().is_empty() {
            updater::DEFAULT_REPO.to_string()
        } else {
            self.settings.update_repo.trim().to_string()
        };
        if title.trim().is_empty() || !repo.contains('/') {
            return;
        }
        let details = with_details.then(|| {
            format!(
                "- Rust Browser: {}\n- Setup type: {}\n- Windows ({})\n- WebView2: {}",
                updater::CURRENT,
                self.fleet.mode,
                std::env::consts::ARCH,
                wry::webview_version().unwrap_or_else(|_| "unknown".into()),
            )
        });
        let url = browser_core::feedback::issue_url(&repo, kind, title, text, details.as_deref());
        self.new_tab(&url, true);
    }

    fn safe_accent(&self) -> String {
        self.settings
            .accent
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || "#(),.% ".contains(*c))
            .collect()
    }

    /// Privacy mode: standalone setups only.
    fn private(&self) -> bool {
        self.fleet.mode == "standalone" && self.settings.private_mode
    }

    /// Everything the Options page shows.
    fn options_state(&self) -> Value {
        json!({
            "settings": self.settings,
            "mode": self.fleet.mode,
            "server": self.reporter.as_ref().map(|r| r.server()).unwrap_or(""),
            "version": updater::CURRENT,
            "restart": self.settings.restart_changes(&self.running_settings),
            "bitwarden": self.bitwarden_state(),
            "isDefault": default_browser::is_default(),
            "cache": self.cache_used.map(|b| json!({
                "usedMb": (b as f64 / 1_048_576.0).round(),
                "dir": self.engine.cache_dir.display().to_string(),
            })),
        })
    }

    /// Push the current settings to every open Options tab.
    fn refresh_options(&self) {
        let js = format!("window.OPT && OPT.update({})", self.options_state());
        for t in self.tabs.tabs() {
            if t.url == OPTIONS_URL
                && let Some(v) = self.views.get(&t.id)
            {
                let _ = v.evaluate_script(&js);
            }
        }
    }

    /// A change made on the Options page. Only known settings are accepted,
    /// and the result must still be a valid Settings.
    fn set_option(&mut self, key: &str, value: Value) {
        const ALLOWED: &[&str] = &[
            "private_mode", "clear_site_data_on_close", "show_bookmarks_bar", "search_url", "restore_session", "theme",
            "accent", "hardware_acceleration", "cache_size_mb", "cache_dir", "unload_idle_minutes",
            "max_loaded_background_tabs", "block_ads", "anti_tracking", "tracking_prevention",
            "blocking_off_sites", "check_for_updates", "bitwarden", "ask_download_location", "download_dir", "link_guard",
        ];
        if !ALLOWED.contains(&key) {
            return;
        }
        let mut j = serde_json::to_value(&self.settings).unwrap_or_default();
        j[key] = value;
        let Ok(mut new) = serde_json::from_value::<Settings>(j) else {
            self.refresh_options();
            return;
        };
        new.cache_size_mb = browser_core::cache::clamp_mb(new.cache_size_mb);
        if !matches!(new.theme.as_str(), "dark" | "light" | "glass" | "glass-color") {
            new.theme = "dark".into();
        }
        if !matches!(new.tracking_prevention.as_str(), "basic" | "balanced" | "strict") {
            new.tracking_prevention = "balanced".into();
        }
        if !new.search_url.contains("{}") {
            new.search_url = self.settings.search_url.clone();
        }
        let was_private = self.private();
        self.settings = new;
        *self.dl_policy.borrow_mut() = (self.settings.ask_download_location, self.settings.download_dir.clone());
        // Settings that take effect right away.
        self.engine.dark = self.settings.theme != "light";
        {
            let mut sh = self.shield.borrow_mut();
            sh.block_ads = self.settings.block_ads;
            sh.guard_on = self.settings.link_guard;
            sh.off_sites = self.settings.blocking_off_sites.iter().cloned().collect();
        }
        if self.settings.link_guard && self.shield.borrow().guard.is_empty() {
            self.load_guard_lists();
        }
        if self.private() && !was_private {
            self.forget_saved_browsing();
        }
        let _ = self.settings.save(&self.paths.settings);
        self.dirty = true;
        self.history_rev += 1;
        self.layout(); // the bookmarks bar may have been switched
        self.render();
        self.refresh_options();
    }

    // ------------------------------------------------------------ Bitwarden

    /// Add Bitwarden to the engine, downloading it first if needed (or if
    /// `reinstall`, to get the latest version).
    fn start_bitwarden(&mut self, reinstall: bool) {
        let dir = passwords::dir(&browser_core::data_dir());
        if !reinstall && passwords::installed(&dir) {
            self.register_bitwarden();
            return;
        }
        if self.bw_status == "installing" {
            return;
        }
        self.bw_status = "installing".into();
        self.close_popup();
        let p = self.proxy.clone();
        std::thread::spawn(move || {
            let r = passwords::download(&dir);
            let _ = p.send_event(Ev::BitwardenDownloaded(r));
        });
        self.render();
        self.refresh_options();
    }

    fn register_bitwarden(&mut self) {
        let dir = passwords::dir(&browser_core::data_dir());
        let p = self.proxy.clone();
        passwords::register(&self.chrome, &dir, move |r| {
            let _ = p.send_event(Ev::BitwardenReady(r));
        });
    }

    fn on_bitwarden(&mut self, ev: Ev) {
        match ev {
            Ev::BitwardenDownloaded(Ok(())) => self.register_bitwarden(),
            Ev::BitwardenDownloaded(Err(e)) | Ev::BitwardenReady(Err(e)) => {
                log(&format!("bitwarden: {e}"));
                self.bw_status = format!("error: {e}");
            }
            Ev::BitwardenReady(Ok(id)) => {
                log(&format!("bitwarden ready: {id}"));
                self.bw_id = Some(id);
                self.bw_status = "ready".into();
            }
            Ev::PopupClose => self.close_popup(),
            Ev::PopupLink(url) => {
                if !self.extension_window(&url) {
                    self.close_popup();
                    self.new_tab(&url, true);
                }
            }
            _ => {}
        }
        self.render();
        self.refresh_options();
    }

    /// Under the Bitwarden button, at the right edge of the toolbar.
    fn popup_rect(&self) -> Rect {
        let (w, h) = self.size;
        let y = self.bar_h() - 2.0;
        let pw = passwords::POPUP_W.min(w);
        let ph = passwords::POPUP_H.min((h - y - 8.0).max(200.0));
        rect((w - pw - 8.0).max(0.0), y, pw, ph)
    }

    fn toggle_popup(&mut self) {
        if self.bw_popup.is_some() {
            self.close_popup();
            return;
        }
        self.open_popup(None);
    }

    /// Bitwarden opens some of its own pages as a separate window (the
    /// "Unlock account" button in a page's autofill menu, for one). Those
    /// go in the Bitwarden panel, where the extension works, not in a tab.
    fn extension_window(&mut self, url: &str) -> bool {
        let Some(id) = self.bw_id.clone() else { return false };
        if !url.starts_with(&format!("chrome-extension://{id}/")) {
            return false;
        }
        self.close_popup();
        self.open_popup(Some(url.to_string()));
        true
    }

    /// Open the Bitwarden panel, on its usual page or on `url`.
    fn open_popup(&mut self, url: Option<String>) {
        if !self.settings.bitwarden {
            self.open_internal(OPTIONS_URL);
            return;
        }
        let Some(id) = self.bw_id.clone() else {
            if self.bw_status.starts_with("error") {
                self.start_bitwarden(true);
            }
            return;
        };
        let page = passwords::popup_page(&passwords::dir(&browser_core::data_dir()));
        let (p1, p2) = (self.proxy.clone(), self.proxy.clone());
        let bounds = self.popup_rect();
        let b = WebViewBuilder::new_with_web_context(&mut self.ctx)
            .with_bounds(bounds)
            .with_background_color(bg_color(&self.settings.theme))
            .with_hotkeys_zoom(false)
            .with_new_window_req_handler(move |url, _| {
                let _ = p1.send_event(Ev::PopupLink(url));
                NewWindowResponse::Deny
            });
        let b = host::platform_builder(b, &self.engine);
        match self.host.build(b) {
            Ok(v) => {
                passwords::on_close_requested(&v, move || {
                    let _ = p2.send_event(Ev::PopupClose);
                });
                let _ = v.load_url(&url.unwrap_or_else(|| format!("chrome-extension://{id}/{page}")));
                let _ = v.focus();
                // A click in the page closes the pop-up, like in Chrome.
                if let Some(a) = self.active_view() {
                    let _ = a.evaluate_script("window.__rbPop = true");
                }
                self.bw_popup = Some(v);
                self.render();
                self.watch_panels();
            }
            Err(e) => log(&format!("bitwarden pop-up: {e}")),
        }
    }

    /// Look at the open panels in a moment, unless that's already planned.
    fn watch_panels(&mut self) {
        if std::mem::replace(&mut self.panel_watch, true) {
            return;
        }
        let p = self.proxy.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            let _ = p.send_event(Ev::PanelCheck);
        });
    }

    /// Bitwarden sizes and closes its "window" itself (its unlock page widens
    /// it on opening, which took it out of the panel and off the browser).
    /// Keep it in the panel, and close the panel when Bitwarden closes it.
    fn check_panels(&mut self) {
        self.panel_watch = false;
        self.each_window(|a| match a.bw_popup.as_ref().map(panel::check) {
            Some(panel::State::PutBack) => log("bitwarden panel had moved, put back"),
            Some(panel::State::Gone) => a.close_popup(),
            _ => {}
        });
        if self.bw_popup.is_some() || self.others.iter().any(|(_, w)| w.bw_popup.is_some()) {
            self.watch_panels();
        }
    }

    // ------------------------------------------------------ site permissions

    fn on_perm_request(&mut self, id: TabId, req: perms::Request) {
        // Only the tab you're looking at may ask; others are blocked this once.
        if self.tabs.active_id() != Some(id) {
            perms::answer(req.key, None);
            return;
        }
        if let Some(p) = self.perm_prompt.as_mut() {
            if p.0 == id && p.1 == req.origin {
                p.2.push(req.key);
                if !p.3.contains(&req.kind) {
                    p.3.push(req.kind);
                }
                self.show_perm_prompt();
            } else {
                self.perm_queue.push((id, req));
            }
            return;
        }
        self.perm_prompt = Some((id, req.origin, vec![req.key], vec![req.kind]));
        self.show_perm_prompt();
    }

    /// After an answer: the next waiting request from the tab on screen.
    fn next_perm(&mut self) {
        while !self.perm_queue.is_empty() {
            let (id, req) = self.perm_queue.remove(0);
            if self.tabs.active_id() == Some(id) {
                self.on_perm_request(id, req);
                // Merge the rest from the same site into this prompt.
                let mut i = 0;
                while i < self.perm_queue.len() {
                    let same = self.perm_prompt.as_ref().is_some_and(|p| p.0 == self.perm_queue[i].0 && p.1 == self.perm_queue[i].1.origin);
                    if same {
                        let (id, r) = self.perm_queue.remove(i);
                        self.on_perm_request(id, r);
                    } else {
                        i += 1;
                    }
                }
                return;
            }
            perms::answer(req.key, None);
        }
    }

    fn show_perm_prompt(&mut self) {
        let Some(p) = self.perm_prompt.take() else { return };
        let site = p.1.split_once("://").map(|x| x.1).unwrap_or(&p.1).to_string();
        let wants: Vec<Value> = p.3.iter().map(|k| {
            let (_, label, icon) = perms::KINDS.iter().find(|x| x.0 == *k).copied().unwrap_or(("", "Something else", ""));
            json!({ "icon": icon, "label": format!("Use your {}", label.to_lowercase()) })
        }).collect();
        let items = vec![
            json!({ "type": "text", "title": format!("{site} wants to") }),
            json!({ "type": "list", "items": wants }),
            json!({ "type": "buttons", "items": [
                { "label": "Block", "action": "perm_block" },
                { "label": "Allow", "action": "perm_allow", "primary": true },
            ] }),
        ];
        let y = if self.fullscreen { 0.0 } else { self.bar_h() };
        self.open_menu(json!({ "kind": "perm", "items": items, "y": y }), 84.0);
        self.perm_prompt = Some(p);
    }

    /// Read the saved decisions, for the site panel or the Options page.
    fn list_perms(&self, site: Option<(String, f64)>) {
        let p = self.proxy.clone();
        perms::list(&self.chrome, move |l| {
            let _ = p.send_event(Ev::PermList(l, site));
        });
    }

    fn on_perm_list(&mut self, list: Vec<perms::Saved>, site: Option<(String, f64)>) {
        let Some((origin, x)) = site else {
            let rows: Vec<Value> = list.iter().map(|(o, k, s)| json!({ "origin": o, "kind": k, "label": perms::label(k), "state": s })).collect();
            let js = format!("window.OPT && OPT.perms && OPT.perms({})", Value::from(rows));
            for t in self.tabs.tabs() {
                if t.url == OPTIONS_URL
                    && let Some(v) = self.views.get(&t.id)
                {
                    let _ = v.evaluate_script(&js);
                }
            }
            return;
        };
        let state = |k: &str| list.iter().find(|(o, kk, _)| *o == origin && *kk == k).map(|x| x.2).unwrap_or("ask");
        let site = origin.split_once("://").map(|x| x.1).unwrap_or(&origin).to_string();
        let mut items = vec![
            json!({ "type": "text", "title": site, "body": if origin.starts_with("https") { "Connection is secure" } else { "Connection is not secure" } }),
            json!({ "type": "sep" }),
        ];
        for (i, (k, label, icon)) in perms::KINDS.iter().enumerate() {
            let v = state(k);
            if i < perms::MAIN || v != "ask" {
                items.push(json!({ "type": "perm", "kind": k, "label": label, "icon": icon, "value": v, "action": "perm_set" }));
            }
        }
        items.push(json!({ "type": "text", "body": "Changes apply the next time the site asks. Reload the page if it already asked." }));
        items.push(json!({ "type": "sep" }));
        items.push(json!({ "icon": "\u{21BA}", "label": "Reset permissions for this site", "action": "perm_reset_site" }));
        items.push(json!({ "icon": "\u{2699}", "label": "All site permissions", "action": "perm_all" }));
        let y = self.bar_h() - 2.0;
        self.open_menu(json!({ "kind": "site", "items": items, "y": y }), x);
        self.site_origin = Some(origin);
    }

    /// Forget saved decisions: one kind or all ("") for a site, or every
    /// site (origin ""). The Options list is refreshed after.
    fn reset_perms(&mut self, origin: &str, kind: &str) {
        let p = self.proxy.clone();
        let (origin, kind) = (origin.to_string(), kind.to_string());
        perms::list(&self.chrome, move |l| {
            let _ = p.send_event(Ev::PermReset(l, origin, kind));
        });
    }

    fn on_perm_reset(&mut self, list: Vec<perms::Saved>, origin: String, kind: String) {
        let todo: Vec<_> = list
            .into_iter()
            .filter(|(o, k, _)| (origin.is_empty() || *o == origin) && (kind.is_empty() || *k == kind))
            .collect();
        // Refresh the Options list once the last one is done.
        let left = std::rc::Rc::new(std::cell::Cell::new(todo.len()));
        if todo.is_empty() {
            self.list_perms(None);
        }
        for (o, k, _) in todo {
            let (left, p) = (left.clone(), self.proxy.clone());
            perms::set(&self.chrome, &o, k, "ask", move || {
                left.set(left.get() - 1);
                if left.get() == 0 {
                    let _ = p.send_event(Ev::PermRefresh);
                }
            });
        }
    }

    fn close_popup(&mut self) {
        // A permission prompt closed without an answer: block this once.
        if let Some((_, _, keys, _)) = self.perm_prompt.take() {
            for k in keys {
                perms::answer(k, None);
            }
            for (_, q) in self.perm_queue.drain(..) {
                perms::answer(q.key, None);
            }
        }
        let had_menu = self.menu.take().is_some();
        if self.bw_popup.take().is_some() || had_menu {
            if let Some(a) = self.active_view() {
                let _ = a.evaluate_script("window.__rbPop = false");
            }
            if let Some(a) = self.active_view() {
                let _ = a.focus();
            }
            self.render();
        }
    }

    fn bitwarden_state(&self) -> Value {
        let dir = passwords::dir(&browser_core::data_dir());
        json!({
            "on": self.settings.bitwarden,
            "status": self.bw_status,
            "open": self.bw_popup.is_some(),
            "version": if passwords::installed(&dir) { passwords::version(&dir) } else { String::new() },
        })
    }

    // ------------------------------------------------------------ downloads

    fn on_download(&mut self, e: downloads::DlEv) {
        use downloads::DlEv;
        match e {
            DlEv::Ask { key, url, suggested } => {
                let owner = {
                    use tao::platform::windows::WindowExtWindows;
                    self.host.window.hwnd()
                };
                let dir = downloads::folder(&self.settings.download_dir);
                let chosen = downloads::save_dialog(owner, &suggested, dir.as_deref());
                match chosen {
                    Some(path) => {
                        if let Some((url, total)) = downloads::resolve(key, Some(&path)) {
                            self.add_download(key, url, path, total);
                        }
                    }
                    None => {
                        downloads::resolve(key, None);
                        log(&format!("download cancelled: {url}"));
                    }
                }
            }
            DlEv::Started { key, url, path, total } => self.add_download(key, url, path, total),
            DlEv::Progress { key, received, total } => {
                if let Some(d) = self.downloads.iter_mut().find(|d| d.key == key) {
                    d.received = received;
                    d.total = total.max(d.total);
                }
            }
            DlEv::Done { key, ok, path } => {
                if let Some(d) = self.downloads.iter_mut().find(|d| d.key == key) {
                    d.state = if ok { "done" } else { "failed" };
                    if ok {
                        d.received = d.total.max(d.received);
                    }
                    if let Some(p) = path.filter(|p| !p.as_os_str().is_empty()) {
                        d.path = p;
                    }
                }
            }
        }
        self.render();
    }

    fn add_download(&mut self, key: u64, url: String, path: PathBuf, total: u64) {
        log(&format!("download: {url} -> {}", path.display()));
        self.downloads.insert(0, Download { key, url, path, received: 0, total, state: "progress" });
        self.downloads.truncate(30);
        if !self.dl_polling {
            self.dl_polling = true;
            self.schedule_dl_poll();
        }
    }

    fn schedule_dl_poll(&self) {
        let p = self.proxy.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(1));
            let _ = p.send_event(Ev::DlPoll);
        });
    }

    /// A download's updates come through the tab it started in. If that tab
    /// is closed (often a blank tab a download link opened), they stop, and
    /// the download looked stuck at 0% even after it had finished. So ask
    /// each download every second, and if it can't answer, see whether its
    /// file is there (the engine saves to a temporary name and renames it to
    /// the real one only when it's complete).
    fn poll_downloads(&mut self) {
        let mut changed = false;
        for d in self.downloads.iter_mut().filter(|d| d.state == "progress") {
            match downloads::poll(d.key) {
                Some((r, t, st)) => {
                    changed |= d.received != r || d.state != st;
                    d.received = r;
                    d.total = t.max(d.total);
                    d.state = st;
                    if st == "done" {
                        d.received = d.total.max(d.received);
                    }
                }
                None => {
                    if let Ok(m) = std::fs::metadata(&d.path)
                        && m.len() > 0
                    {
                        d.state = "done";
                        d.received = m.len();
                        d.total = d.total.max(m.len());
                        changed = true;
                    }
                }
            }
        }
        if changed {
            self.render();
        }
        if self.downloads.iter().any(|d| d.state == "progress") {
            self.schedule_dl_poll();
        } else {
            self.dl_polling = false;
        }
    }

    /// The » at the end of the bookmarks bar: the bookmarks that didn't fit.
    fn bookmarks_menu(&mut self, from: usize, x: f64) {
        let mut items: Vec<Value> = self
            .bookmarks
            .items()
            .iter()
            .take(100)
            .skip(from)
            .take(30)
            .map(|b| {
                let label = if b.title.trim().is_empty() { b.url.clone() } else { b.title.clone() };
                json!({ "icon": "\u{2606}", "label": label, "action": "bm_go", "args": { "id": b.id } })
            })
            .collect();
        if items.is_empty() {
            return;
        }
        items.push(json!({ "type": "sep" }));
        items.push(json!({ "icon": "\u{2630}", "label": "All bookmarks", "action": "bm_all" }));
        let x = (self.size.0 - MENU_W - 8.0).min(x).max(8.0);
        let y = self.bar_h() - 2.0;
        self.open_menu(json!({ "kind": "bookmarks", "items": items, "y": y }), x);
    }

    fn downloads_menu(&mut self, x: f64) {
        let mut items = Vec::new();
        for d in self.downloads.iter().take(10) {
            let name = d.path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| d.url.clone());
            match d.state {
                "progress" => {
                    let pct = (d.received * 100).checked_div(d.total).map(|p| format!("{p}%")).unwrap_or_else(|| human_size(d.received));
                    items.push(json!({ "icon": "\u{2193}", "label": name, "badge": pct, "action": "dl_show", "args": { "key": d.key } }));
                    items.push(json!({ "icon": "\u{00D7}", "label": "Cancel download", "action": "dl_cancel",
                                       "args": { "key": d.key }, "danger": true }));
                }
                "done" => {
                    items.push(json!({ "icon": "\u{2713}", "label": name, "badge": human_size(d.total.max(d.received)),
                                       "action": "dl_open", "args": { "key": d.key } }));
                    items.push(json!({ "icon": "\u{1F4C2}", "label": "Show in folder", "action": "dl_show", "args": { "key": d.key } }));
                }
                _ => items.push(json!({ "icon": "!", "label": name, "badge": "FAILED", "action": "noop", "danger": true })),
            }
        }
        if !items.is_empty() {
            items.push(json!({ "type": "sep" }));
        }
        items.push(json!({ "icon": "\u{1F4C1}", "label": "Open downloads folder", "action": "dl_folder" }));
        if self.downloads.iter().any(|d| d.state != "progress") {
            items.push(json!({ "icon": "\u{00D7}", "label": "Clear finished downloads from this list", "action": "dl_clear" }));
        }
        // Under the downloads button, at the right of the toolbar.
        let x = (self.size.0 - MENU_W - 8.0).min(x);
        // This menu hangs under the toolbar rather than the tab strip.
        let y = self.bar_h() - 2.0;
        self.open_menu(json!({ "kind": "downloads", "items": items, "y": y }), x);
    }

    // ---------------------------------------------------------- tab islands

    /// Open a drop-down menu under the tab strip at `x`.
    fn open_menu(&mut self, spec: Value, x: f64) {
        let island = spec["island"].as_u64().map(|i| i as browser_core::tabs::IslandId);
        let tab = spec["tab"].as_u64();
        self.close_popup();
        let theme = match self.settings.theme.as_str() {
            t @ ("light" | "glass") => t,
            "glass-color" => "glass tint",
            _ => "dark",
        };
        let html = MENU_HTML
            .replace("__THEME__", theme)
            .replace("__ACCENT__", &self.safe_accent())
            .replace("__SPEC__", &spec.to_string().replace("</", "<\\/"));
        let (w, h) = self.size;
        let y = spec["y"].as_f64().unwrap_or(38.0);
        let (mx, mw) = (x.min(w - MENU_W).max(0.0), MENU_W.min(w));
        let bounds = rect(mx, y, mw, (h - y - 8.0).clamp(60.0, 420.0));
        let (p1, p2) = (self.proxy.clone(), self.proxy.clone());
        let b = WebViewBuilder::new_with_web_context(&mut self.ctx)
            .with_bounds(bounds)
            .with_html(html)
            .with_background_color(bg_color(&self.settings.theme))
            .with_hotkeys_zoom(false)
            .with_navigation_handler(|url| is_own_page_source(&url))
            .with_ipc_handler(move |r| {
                let src = r.uri().to_string();
                let _ = p1.send_event(Ev::Menu(src, r.into_body()));
            });
        let b = host::platform_builder(b, &self.engine);
        match self.host.build(b) {
            Ok(v) => {
                passwords::on_close_requested(&v, move || {
                    let _ = p2.send_event(Ev::PopupClose);
                });
                let _ = v.focus();
                if let Some(a) = self.active_view() {
                    let _ = a.evaluate_script("window.__rbPop = true");
                }
                self.menu = Some(Menu { view: v, x: mx, y, w: mw, island, tab });
                self.render();
            }
            Err(e) => log(&format!("menu: {e}")),
        }
    }

    fn island_menu(&mut self, isl: browser_core::tabs::IslandId, x: f64, focus_name: bool) {
        let Some(island) = self.tabs.island(isl).cloned() else { return };
        let tabs = self.tabs.island_tabs(isl);
        let mut items = vec![
            json!({ "type": "input", "value": island.name, "action": "rename", "placeholder": "Island name", "focus": focus_name }),
            json!({ "type": "swatches", "colors": browser_core::tabs::ISLAND_COLORS, "value": island.color, "action": "color" }),
            json!({ "type": "sep" }),
            json!({ "icon": "+", "label": "New tab in tab island", "action": "island_newtab" }),
            json!({ "icon": "\u{2606}", "label": "Save tab island as bookmarks", "action": "island_save" }),
            json!({ "icon": if island.collapsed { "\u{25B8}" } else { "\u{25BE}" },
                    "label": if island.collapsed { "Expand tab island" } else { "Collapse tab island" }, "action": "island_collapse" }),
            json!({ "icon": "\u{00D7}", "label": "Close tab island", "badge": format!("{} TAB{}", tabs.len(), if tabs.len() == 1 { "" } else { "S" }),
                    "action": "island_close", "danger": true }),
            json!({ "type": "sep" }),
        ];
        for id in tabs {
            if let Some(t) = self.tabs.get(id) {
                items.push(json!({ "icon": "\u{2022}", "label": tab_label(t), "action": "goto", "args": { "id": id },
                                   "on": self.tabs.active_id() == Some(id) }));
            }
        }
        self.open_menu(json!({ "kind": "island", "island": isl, "color": island.color, "items": items }), x);
    }

    fn tab_menu(&mut self, id: TabId, x: f64) {
        let Some(t) = self.tabs.get(id) else { return };
        let (pinned, island, muted) = (t.pinned, t.island, t.muted);
        let mut items = vec![json!({ "icon": "+", "label": "Add tab to new tab island", "action": "island_new" })];
        for i in self.tabs.islands() {
            if Some(i.id) != island {
                items.push(json!({ "dot": i.color, "label": format!("Add to \"{}\"", i.name), "action": "island_add", "args": { "island": i.id } }));
            }
        }
        if island.is_some() {
            items.push(json!({ "icon": "\u{2212}", "label": "Remove from tab island", "action": "island_remove" }));
        }
        items.push(json!({ "type": "sep" }));
        items.push(json!({ "icon": "\u{1F4CC}", "label": if pinned { "Unpin tab" } else { "Pin tab" }, "action": "pin" }));
        items.push(json!({ "icon": "\u{29C9}", "label": "Duplicate tab", "action": "duplicate" }));
        items.push(json!({ "icon": if muted { "\u{1F50A}" } else { "\u{1F507}" }, "label": if muted { "Unmute tab" } else { "Mute tab" }, "action": "mute" }));
        items.push(json!({ "icon": "\u{00D7}", "label": "Close tab", "action": "close_tab", "danger": true }));
        self.open_menu(json!({ "kind": "tab", "tab": id, "items": items }), x);
    }

    /// A choice made in a drop-down menu.
    fn on_menu(&mut self, src: &str, body: &str) {
        if !is_own_page_source(src) || self.menu.is_none() {
            return;
        }
        let Ok(m) = serde_json::from_str::<Value>(body) else { return };
        // What the open menu is about, from the menu itself (kept in Rust).
        let (isl, spec_tab, menu_x) = {
            let mm = self.menu.as_ref().unwrap();
            (mm.island, mm.tab, mm.x)
        };
        let a = m["a"].as_str().unwrap_or("");
        match a {
            "size" => {
                if let (Some(mm), Some(h)) = (&self.menu, m["h"].as_f64()) {
                    let (_, wh) = self.size;
                    let y = mm.y;
                    let rh = (h + 2.0).min(wh - y - 8.0).max(40.0);
                    let _ = mm.view.set_bounds(rect(mm.x, y, mm.w, rh));
                }
                return;
            }
            "close" => {}
            "dl_open" | "dl_show" => {
                if let Some(d) = m["key"].as_u64().and_then(|k| self.downloads.iter().find(|d| d.key == k)) {
                    downloads::open(&d.path, a == "dl_show");
                }
            }
            "dl_cancel" => {
                if let Some(k) = m["key"].as_u64() {
                    downloads::cancel(k);
                }
            }
            "bm_go" => {
                let url = self.bookmarks.items().iter().find(|b| Some(b.id) == m["id"].as_u64().map(|i| i as _)).map(|b| b.url.clone());
                if let Some(url) = url {
                    let here = self.tabs.active_id();
                    self.open_from(here, &url, false);
                }
            }
            "bm_all" => self.open_internal(BOOKMARKS_URL),
            "perm_allow" | "perm_block" => {
                if let Some((_, _, keys, _)) = self.perm_prompt.take() {
                    for k in keys {
                        perms::answer(k, Some(a == "perm_allow"));
                    }
                }
                self.close_popup();
                self.next_perm();
                return;
            }
            "perm_set" => {
                if let (Some(origin), Some(kind), Some(v)) = (self.site_origin.clone(), m["kind"].as_str(), m["v"].as_str()) {
                    perms::set(&self.chrome, &origin, kind, v, || {});
                }
                return;
            }
            "perm_reset_site" => {
                if let Some(origin) = self.site_origin.clone() {
                    self.reset_perms(&origin, "");
                }
            }
            "perm_all" => self.open_internal(OPTIONS_URL),
            "dl_folder" => {
                let dir = downloads::folder(&self.settings.download_dir).unwrap_or_else(downloads::default_folder);
                let _ = std::process::Command::new("explorer.exe").arg(dir).spawn();
            }
            "dl_clear" => self.downloads.retain(|d| d.state == "progress"),
            "rename" => {
                if let (Some(i), Some(name)) = (isl.and_then(|i| self.tabs.island_mut(i)), m["v"].as_str()) {
                    let name: String = name.trim().chars().take(40).collect();
                    if !name.is_empty() {
                        i.name = name;
                    }
                }
                self.dirty = true;
                self.render();
                return;
            }
            "color" => {
                if let (Some(i), Some(c)) = (isl.and_then(|i| self.tabs.island_mut(i)), m["v"].as_str())
                    && browser_core::tabs::ISLAND_COLORS.contains(&c)
                {
                    i.color = c.to_string();
                }
                self.dirty = true;
                self.render();
                return;
            }
            "island_newtab" => {
                if let Some(i) = isl {
                    self.close_popup();
                    let id = self.tabs.open(NEWTAB_URL, false, now_ms());
                    self.tabs.add_to_island(id, i);
                    self.activate(id);
                }
            }
            "island_save" => {
                if let Some(i) = isl {
                    for id in self.tabs.island_tabs(i) {
                        if let Some(t) = self.tabs.get(id)
                            && (t.url.starts_with("http") || t.url.starts_with("file:"))
                            && !self.bookmarks.contains(&t.url)
                        {
                            let (u, title) = (t.url.clone(), t.title.clone());
                            self.bookmarks.add(&u, &title, now_ms());
                        }
                    }
                    self.bookmarks_changed();
                }
            }
            "island_collapse" => {
                if let Some(i) = isl {
                    self.toggle_island(i);
                }
            }
            "island_close" => {
                if let Some(i) = isl {
                    self.close_popup();
                    for id in self.tabs.island_tabs(i) {
                        self.close_tab(id);
                    }
                }
            }
            "goto" => {
                if let Some(id) = m["id"].as_u64() {
                    self.close_popup();
                    self.activate(id);
                }
            }
            "island_new" | "island_add" | "island_remove" | "pin" | "duplicate" | "close_tab" => {
                let Some(tab) = spec_tab else { return };
                self.close_popup();
                match a {
                    "island_new" => {
                        if let Some(i) = self.tabs.new_island(tab) {
                            // Name it right away, like in Opera.
                            self.dirty = true;
                            self.render();
                            self.island_menu(i, menu_x, true);
                            return;
                        }
                    }
                    "island_add" => {
                        if let Some(i) = m["island"].as_u64() {
                            self.tabs.add_to_island(tab, i as u32);
                        }
                    }
                    "island_remove" => self.tabs.remove_from_island(tab),
                    "pin" => self.tabs.toggle_pin(tab),
                    "mute" => self.toggle_mute(tab),
                    "duplicate" => {
                        if let Some(url) = self.tabs.get(tab).map(|t| t.url.clone()) {
                            let id = self.tabs.open(&url, false, now_ms());
                            if let Some(isl) = self.tabs.get(tab).and_then(|t| t.island) {
                                self.tabs.add_to_island(id, isl);
                            }
                            self.activate(id);
                        }
                    }
                    "close_tab" => self.close_tab(tab),
                    _ => {}
                }
            }
            _ => return,
        }
        self.close_popup();
        self.dirty = true;
        self.render();
    }

    fn toggle_island(&mut self, i: browser_core::tabs::IslandId) {
        let collapse = self.tabs.island(i).is_some_and(|x| !x.collapsed);
        if let Some(x) = self.tabs.island_mut(i) {
            x.collapsed = collapse;
        }
        // Collapsing the island you're in moves you to a tab outside it.
        if collapse && self.tabs.active().is_some_and(|t| t.island == Some(i)) {
            let next = self.tabs.tabs().iter().find(|t| t.island != Some(i)).map(|t| t.id);
            match next {
                Some(id) => self.activate(id),
                None => {
                    self.new_tab(NEWTAB_URL, false);
                }
            }
            // Activating re-opens a collapsed island; keep it collapsed.
            if let Some(x) = self.tabs.island_mut(i) {
                x.collapsed = true;
            }
        }
        self.dirty = true;
        self.render();
    }

    /// Remember the window's spot after a move or resize (only while it is
    /// a normal window: not maximized, minimized or full screen).
    fn note_placement(&mut self) {
        if self.cur != 0 {
            return;
        }
        let w = &self.host.window;
        if w.is_minimized() || self.fullscreen {
            return;
        }
        let max = w.is_maximized();
        let mut p = self.placement.unwrap_or(browser_core::placement::Placement {
            x: 0, y: 0, w: 1280, h: 820, maximized: false,
        });
        if !max {
            let (Ok(pos), size) = (w.outer_position(), w.inner_size()) else { return };
            if size.width < 200 || size.height < 150 {
                return;
            }
            p.x = pos.x;
            p.y = pos.y;
            p.w = size.width;
            p.h = size.height;
        }
        p.maximized = max;
        if self.placement != Some(p) {
            self.placement = Some(p);
            self.placement_dirty = true;
        }
    }

    // ------------------------------------------------------------- windows

    /// Swap this window's things with App's own fields.
    fn swap_win(&mut self, w: &mut WinState) {
        use std::mem::swap;
        swap(&mut self.host, &mut w.host);
        swap(&mut self.chrome, &mut w.chrome);
        swap(&mut self.chrome_ready, &mut w.chrome_ready);
        swap(&mut self.views, &mut w.views);
        swap(&mut self.tabs, &mut w.tabs);
        swap(&mut self.size, &mut w.size);
        swap(&mut self.palette_open, &mut w.palette_open);
        swap(&mut self.fullscreen, &mut w.fullscreen);
        swap(&mut self.was_maximized, &mut w.was_maximized);
        swap(&mut self.bw_popup, &mut w.bw_popup);
        swap(&mut self.menu, &mut w.menu);
        swap(&mut self.bg_click, &mut w.bg_click);
        swap(&mut self.bg_last, &mut w.bg_last);
        swap(&mut self.perm_prompt, &mut w.perm_prompt);
        swap(&mut self.perm_queue, &mut w.perm_queue);
        swap(&mut self.site_origin, &mut w.site_origin);
        swap(&mut self.spare, &mut w.spare);
        swap(&mut self.spare_pending, &mut w.spare_pending);
        swap(&mut self.prerender, &mut w.prerender);
    }

    /// Make window `w` the one App's fields are about.
    fn focus_win(&mut self, w: usize) {
        if w == self.cur {
            return;
        }
        let Some(i) = self.others.iter().position(|(n, _)| *n == w) else { return };
        let (_, mut st) = self.others.remove(i);
        self.swap_win(&mut st);
        self.others.push((self.cur, st));
        self.cur = w;
    }

    /// The window a tab is in.
    fn win_of_tab(&self, id: TabId) -> Option<usize> {
        if self.tabs.get(id).is_some() {
            return Some(self.cur);
        }
        self.others.iter().find(|(_, s)| s.tabs.get(id).is_some()).map(|(n, _)| *n)
    }

    /// Run `f` for each window (each one in turn in App's fields), then come
    /// back to the window that was current.
    fn each_window(&mut self, f: impl Fn(&mut Self)) {
        let back = self.cur;
        let all: Vec<usize> = std::iter::once(self.cur).chain(self.others.iter().map(|(n, _)| *n)).collect();
        for w in all {
            self.focus_win(w);
            f(self);
        }
        self.focus_win(back);
    }

    /// Open a new window with `tabs` (and the moved tab's page, if any), and
    /// make it current. `at` is where on screen it goes (top-left).
    fn new_window(
        &mut self,
        target: &EventLoopWindowTarget<Ev>,
        at: Option<(f64, f64)>,
        tabs: TabManager,
        moved: Option<(TabId, WebView)>,
    ) -> Option<usize> {
        let n = self.next_win;
        let (w, h) = self.size;
        use tao::platform::windows::WindowBuilderExtWindows;
        let mut wb = WindowBuilder::new()
            .with_title("Rust Browser")
            .with_decorations(false)
            .with_undecorated_shadow(true)
            .with_min_inner_size(tao::dpi::LogicalSize::new(480.0, 300.0))
            .with_inner_size(tao::dpi::LogicalSize::new(w.max(800.0), h.max(500.0)))
            .with_background_color(bg_color(&self.settings.theme))
            .with_window_icon(
                tao::window::Icon::from_rgba(include_bytes!("../assets/icon-64.rgba").to_vec(), 64, 64).ok(),
            );
        if let Some((x, y)) = at {
            wb = wb.with_position(tao::dpi::LogicalPosition::new(x, y));
        }
        let window = match wb.build(target) {
            Ok(w) => w,
            Err(e) => {
                log(&format!("new window: {e}"));
                return None;
            }
        };
        let size = window.inner_size().to_logical::<f64>(window.scale_factor());
        let wid = window.id();
        let host = Host::new(window);
        let bar = self.bar_h();
        let chrome = match make_chrome(&host, &mut self.ctx, &self.proxy, &self.engine, &self.settings.theme, (size.width, bar), n) {
            Ok(c) => c,
            Err(e) => {
                log(&format!("new window toolbar: {e}"));
                return None;
            }
        };
        if let Some((_, v)) = &moved {
            use tao::platform::windows::WindowExtWindows;
            use wry::WebViewExtWindows;
            let _ = v.reparent(host.window.hwnd());
        }
        let mut views = HashMap::new();
        if let Some((id, v)) = moved {
            views.insert(id, v);
        }
        let active = tabs.active_id().or_else(|| tabs.tabs().first().map(|t| t.id));
        self.others.push((
            n,
            WinState {
                host,
                chrome,
                chrome_ready: false,
                views,
                tabs,
                size: (size.width, size.height),
                palette_open: false,
                fullscreen: false,
                was_maximized: false,
                bw_popup: None,
                menu: None,
                bg_click: None,
                bg_last: None,
                perm_prompt: None,
                perm_queue: Vec::new(),
                site_origin: None,
                spare: None,
                spare_pending: false,
                prerender: None,
            },
        ));
        self.next_win += 1;
        self.win_ids.insert(wid, n);
        self.close_popup();
        self.focus_win(n);
        if let Some(id) = active {
            self.activate(id);
        }
        self.layout();
        self.dirty = true;
        Some(n)
    }

    /// A tab was dragged off the tab strip: move it into a window of its
    /// own, where it was dropped. Its page moves with it, still loaded.
    fn tear_off(&mut self, target: &EventLoopWindowTarget<Ev>, id: TabId, x: f64, y: f64) {
        let Some(w) = self.win_of_tab(id) else { return };
        self.focus_win(w);
        if self.tabs.len() < 2 {
            return;
        }
        self.close_popup();
        let view = self.views.remove(&id);
        if let Some(v) = &view {
            let _ = v.set_visible(false);
        }
        let Some((tab, next)) = self.tabs.detach(id) else { return };
        if let Some(n) = next {
            self.activate(n);
        }
        self.render();
        let mut tm = TabManager::with_id_base(id_base(self.next_win));
        tm.adopt(tab);
        tm.activate(id, now_ms());
        // The pointer ends up over the new window's tab, near its left.
        let at = Some((x - 90.0, (y - 18.0).max(0.0)));
        if self.new_window(target, at, tm, view.map(|v| (id, v))).is_some() {
            log(&format!("tab {id} moved to window {}", self.cur));
        }
    }

    /// A tab from another window was dropped on this window's tab strip.
    fn take_tab_from(&mut self, id: TabId, to: usize) {
        let here = self.cur;
        let Some(w) = self.win_of_tab(id).filter(|&w| w != here) else { return };
        self.focus_win(w);
        self.close_popup();
        let view = self.views.remove(&id);
        let Some((tab, next)) = self.tabs.detach(id) else {
            self.focus_win(here);
            return;
        };
        let emptied = self.tabs.is_empty();
        if let Some(n) = next {
            self.activate(n);
        }
        self.render();
        self.focus_win(here);
        if let Some(v) = view {
            use tao::platform::windows::WindowExtWindows;
            use wry::WebViewExtWindows;
            let _ = v.reparent(self.host.window.hwnd());
            self.views.insert(id, v);
        }
        self.tabs.adopt(tab);
        self.tabs.move_to(id, to);
        self.activate(id);
        self.layout();
        if emptied {
            self.close_window(w);
            self.focus_win(here);
        }
        self.dirty = true;
    }

    /// Close window `w` (not the last one): its tabs go with it.
    fn close_window(&mut self, w: usize) {
        if self.others.is_empty() {
            self.exit = Some(false);
            return;
        }
        self.focus_win(w);
        self.close_popup();
        for id in self.tabs.tabs().iter().map(|t| t.id).collect::<Vec<_>>() {
            self.shield.borrow_mut().forget(id);
        }
        // Swap another window in; this one's things are dropped with `st`.
        let (n, mut st) = self.others.remove(0);
        self.swap_win(&mut st);
        self.cur = n;
        self.win_ids.retain(|_, v| *v != w);
        st.views.clear();
        st.spare = None;
        drop(st);
        self.dirty = true;
        self.render();
    }

    fn save_placement(&mut self) {
        if let Some(p) = self.placement
            && std::mem::take(&mut self.placement_dirty)
        {
            let _ = p.save(&self.paths.window);
        }
    }

    /// Delete the saved session and history files (privacy mode).
    fn forget_saved_browsing(&self) {
        let _ = std::fs::remove_file(&self.paths.session);
        let _ = std::fs::remove_file(&self.paths.history);
    }

    /// Switch to an open Options / History tab, or open one.
    fn open_internal(&mut self, url: &str) {
        let existing = self.tabs.tabs().iter().find(|t| t.url == url).map(|t| t.id);
        match existing {
            Some(id) => self.activate(id),
            None => {
                self.new_tab(url, true);
            }
        }
    }

    /// Create the webview for a tab (it is hidden until activated).
    fn load_view(&mut self, id: TabId) {
        if self.views.contains_key(&id) {
            return;
        }
        let Some(tab) = self.tabs.get(id) else { return };
        let (url, zoom) = (tab.url.clone(), tab.zoom);
        let bounds = self.content_rect();
        let newtab = self.internal_html(&url);
        // Pages are drawn on white like every browser; only the new-tab page
        // (which paints its own background) uses the theme colour.
        let bg = if newtab.is_some() {
            bg_color(&self.settings.theme)
        } else {
            (255, 255, 255, 255)
        };
        // Use the spare webview made ahead of time if there is one (like
        // Chrome's spare renderer): the tab then skips the engine start-up.
        let v = match self.spare.take() {
            Some((v, slot)) => {
                if self.prerender.take().is_some() {
                    host::set_muted(&v, false);
                }
                self.shield.borrow_mut().forget(0);
                slot.set(id);
                let _ = v.set_bounds(bounds);
                let _ = v.set_background_color(bg);
                log(&format!("tab {id}: using the spare webview"));
                v
            }
            None => match self.build_tab_view(std::rc::Rc::new(std::cell::Cell::new(id)), bounds, bg) {
                Some(v) => v,
                None => return,
            },
        };
        // Web pages are loaded only after the Shield hooks are installed, so
        // the very first page of a tab gets request blocking and scriptlets.
        match newtab {
            Some(html) => {
                let _ = v.load_html(&html);
            }
            None => {
                self.first_load.insert(id);
                // Woken from sleep: continue the song or video where it was.
                if let Some((u, t)) = self.tabs.get(id).and_then(|t| t.media.clone())
                    && u == url
                {
                    self.resume_media.insert(id, t);
                }
                let _ = v.load_url(&url);
            }
        }
        if (zoom - 1.0).abs() > 0.001 {
            let _ = v.zoom(zoom);
        }
        if self.tabs.get(id).is_some_and(|t| t.muted) {
            host::set_muted(&v, true);
        }
        self.views.insert(id, v);
        if let Some(t) = self.tabs.get_mut(id) {
            t.unloaded = false;
        }
        self.schedule_spare();
    }

    /// A hidden, empty webview with every hook installed. `slot` says which
    /// tab it belongs to (0 = none yet: a spare), so its events reach the
    /// right tab once it is used.
    fn build_tab_view(
        &mut self,
        slot: std::rc::Rc<std::cell::Cell<TabId>>,
        bounds: Rect,
        bg: (u8, u8, u8, u8),
    ) -> Option<WebView> {
        let ev = |slot: &std::rc::Rc<std::cell::Cell<TabId>>| slot.clone();
        let (s1, s2, s3, s4, s5) = (ev(&slot), ev(&slot), ev(&slot), ev(&slot), ev(&slot));
        let (p1, p2, p3, p4) = (
            self.proxy.clone(),
            self.proxy.clone(),
            self.proxy.clone(),
            self.proxy.clone(),
        );
        let init = if self.settings.anti_tracking {
            format!("{INJECT_JS}\n{}", shield::GPC_JS)
        } else {
            INJECT_JS.to_string()
        };
        let (nav_shield, p5) = (self.shield.clone(), self.proxy.clone());
        let mut b = WebViewBuilder::new_with_web_context(&mut self.ctx)
            .with_bounds(bounds)
            .with_visible(false)
            .with_background_color(bg)
            .with_devtools(true)
            .with_hotkeys_zoom(false)
            // Never take focus when created: a tab (or the spare made in the
            // background) must not pull you out of the address bar.
            .with_focused(false)
            .with_initialization_script(init)
            .with_ipc_handler(move |r| {
                let src = r.uri().to_string();
                let _ = p1.send_event(Ev::Page(s1.get(), PageEv::Ipc(src, r.into_body())));
            })
            .with_document_title_changed_handler(move |t| {
                let _ = p2.send_event(Ev::Page(s2.get(), PageEv::Title(t)));
            })
            .with_on_page_load_handler(move |e, url| {
                let started = matches!(e, PageLoadEvent::Started);
                let _ = p3.send_event(Ev::Page(s3.get(), PageEv::Load { started, url }));
            })
            .with_new_window_req_handler(move |url, _| {
                // Popups and target=_blank links open as tabs, never windows.
                let _ = p4.send_event(Ev::Page(s4.get(), PageEv::NewWindow(url)));
                NewWindowResponse::Deny
            });
        // Main-frame navigations: remember the page for third-party rules and
        // strip tracking parameters. (WebView2 reports main-frame only.)
        b = b.with_navigation_handler(move |url| {
            let id = s5.get();
            if id == 0 {
                // The spare loading a page ahead of time: block ads there too.
                let mut sh = nav_shield.borrow_mut();
                sh.page_urls.insert(0, url.clone());
                sh.blocked.insert(0, 0);
                return true;
            }
            if nav_shield.borrow().guard_blocks(&url) {
                let _ = p5.send_event(Ev::Page(id, PageEv::Dangerous(url)));
                return false;
            }
            match nav_shield.borrow_mut().on_navigation(id, &url) {
                Some(c) => {
                    let _ = p5.send_event(Ev::Page(id, PageEv::Redirect(c)));
                    false
                }
                None => true,
            }
        });
        b = host::platform_builder(b, &self.engine);
        let v = match self.host.build(b) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("rust-browser: could not create webview: {e}");
                return None;
            }
        };
        let p = self.proxy.clone();
        shield::install(
            &v,
            slot.clone(),
            self.shield.clone(),
            move |t| {
                let _ = p.send_event(Ev::Blocked(t));
            },
            &self.settings.tracking_prevention,
        );
        let (p, s) = (self.proxy.clone(), slot.clone());
        host::on_shortcut(&v, move |c| {
            let _ = p.send_event(Ev::Page(s.get(), PageEv::Shortcut(c)));
        });
        let (p, s) = (self.proxy.clone(), slot.clone());
        perms::hook(&v, move |req| {
            let _ = p.send_event(Ev::Page(s.get(), PageEv::Perm(req)));
        });
        let (p, s) = (self.proxy.clone(), slot.clone());
        host::on_audio_changed(&v, move |playing| {
            let _ = p.send_event(Ev::Page(s.get(), PageEv::Audio(playing)));
        });
        let (p, s) = (self.proxy.clone(), slot.clone());
        host::on_url_changed(&v, move |u, same_doc| {
            let _ = p.send_event(Ev::Page(s.get(), PageEv::Url(u, same_doc)));
        });
        let (p, pol, s) = (self.proxy.clone(), self.dl_policy.clone(), slot.clone());
        downloads::hook(
            &v,
            move || {
                let (ask, folder) = pol.borrow().clone();
                downloads::Policy { ask, folder }
            },
            move |e| {
                // Sent first, so the tab knows before its load finishes.
                if matches!(e, downloads::DlEv::Ask { .. } | downloads::DlEv::Started { .. }) {
                    let _ = p.send_event(Ev::Page(s.get(), PageEv::Downloading));
                }
                let _ = p.send_event(Ev::Download(e));
            },
        );
        Some(v)
    }

    /// Script for the spare webview's empty page that opens connections to
    /// your most visited sites, so their first page load skips the
    /// handshake. (Run in the blank page the engine starts with: loading a
    /// page of our own would leave it in the tab's history, so Back would
    /// go to a blank page.)
    fn preconnect_js(&self) -> String {
        let origins: Vec<String> = if self.private() {
            Vec::new()
        } else {
            self.history
                .top_sites(8)
                .into_iter()
                .map(|(_, u)| u.trim_end_matches('/').to_string())
                .filter(|o| o.starts_with("http"))
                .collect()
        };
        format!(
            "(function(){{{}.forEach(function(o){{var l=document.createElement('link');l.rel='preconnect';l.href=o;(document.head||document.documentElement).appendChild(l);}})}})()",
            json!(origins)
        )
    }

    /// Open a connection to a site you're typing, so it's ready on Enter.
    fn preconnect(&self, host: &str) {
        let Some(h) = browser_core::prewarm::clean_host(host) else { return };
        if self.prerender.is_some() {
            return;
        }
        if let Some((v, _)) = &self.spare {
            let _ = v.evaluate_script(&format!(
                "(function(){{var l=document.createElement('link');l.rel='preconnect';l.href='https://{h}';(document.head||document.documentElement).appendChild(l);}})()"
            ));
        }
    }

    /// Typing a site you visit often in a new tab: load it in the spare
    /// webview now, so it shows instantly when you press Enter.
    fn maybe_prerender(&mut self, host: &str) {
        let in_new_tab = self.tabs.active().is_some_and(|t| t.url == NEWTAB_URL);
        let Some(h) = browser_core::prewarm::clean_host(host) else { return };
        let h = h.strip_prefix("www.").unwrap_or(&h).to_string();
        if !in_new_tab || self.private() || self.spare.is_none() {
            return;
        }
        let Some((_, url)) = self.history.top_sites(12).into_iter().find(|(_, u)| {
            browser_core::prewarm::clean_host(u).is_some_and(|x| x.strip_prefix("www.").unwrap_or(&x) == h)
        }) else {
            return;
        };
        if self.prerender.as_ref().is_some_and(|p| p.url == url) {
            return;
        }
        self.prerender_gen += 1;
        let generation = self.prerender_gen;
        if let Some((v, _)) = &self.spare {
            host::set_muted(v, true);
            let _ = v.load_url(&url);
        }
        log(&format!("loading {url} ahead of time"));
        self.prerender = Some(Prerender { url, generation, loaded: false, title: String::new() });
        let p = self.proxy.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(10));
            let _ = p.send_event(Ev::PrerenderExpired(generation));
        });
    }

    /// Not opened in time: free the page and go back to an empty spare.
    fn prerender_expired(&mut self, generation: u64) {
        if self.prerender.as_ref().is_some_and(|p| p.generation == generation) {
            self.prerender = None;
            self.shield.borrow_mut().forget(0);
            // Close it rather than reuse it: the page would stay in the next
            // tab's Back history.
            self.spare = None;
            self.schedule_spare();
            log("page loaded ahead of time was not opened; dropped");
        }
    }

    fn on_spare_page(&mut self, ev: PageEv) {
        let Some(p) = self.prerender.as_mut() else { return };
        match ev {
            PageEv::Load { started: false, url } if url.starts_with("http") => {
                p.loaded = true;
            }
            PageEv::Title(t) => p.title = t,
            _ => {}
        }
    }

    /// Pressing Enter on the site being loaded ahead: show that page in the
    /// tab instead of starting the load again.
    fn use_prerender(&mut self, id: TabId, url: &str) -> bool {
        let same = |a: &str, b: &str| a.trim_end_matches('/') == b.trim_end_matches('/');
        let ok = self.prerender.as_ref().is_some_and(|p| same(&p.url, url))
            && self.tabs.get(id).is_some_and(|t| t.url == NEWTAB_URL)
            && self.spare.is_some();
        if !ok {
            return false;
        }
        let p = self.prerender.take().unwrap();
        let (v, slot) = self.spare.take().unwrap();
        slot.set(id);
        host::set_muted(&v, false);
        {
            let mut sh = self.shield.borrow_mut();
            if let Some(u) = sh.page_urls.remove(&0) {
                sh.page_urls.insert(id, u);
            }
            let n = sh.blocked.remove(&0).unwrap_or(0);
            sh.blocked.insert(id, n);
        }
        let shown = v.url().ok().filter(|u| u.starts_with("http")).unwrap_or(p.url.clone());
        let title = if p.title.is_empty() { host::title(&v) } else { p.title };
        let _ = v.set_bounds(self.content_rect());
        let _ = v.set_visible(!self.palette_open);
        host::set_foreground(&v, true);
        let _ = v.focus();
        if let Some(old) = self.views.insert(id, v) {
            let _ = old.set_visible(false);
        }
        if let Some(t) = self.tabs.get_mut(id) {
            t.url = shown.clone();
            t.title = title.clone();
            t.unloaded = false;
            t.loading = !p.loaded;
        }
        if p.loaded {
            self.history.visit(&shown, now_ms());
            self.history.set_title(&shown, &title);
            self.history_rev += 1;
            if let Some(r) = &self.reporter {
                r.report(&shown, &title, now_ms());
            }
            self.apply_cosmetics(id, &shown);
            if let Some(v) = self.views.get(&id) {
                let _ = v.evaluate_script(shield::COLLECT_JS);
            }
        }
        if !p.loaded {
            self.watch_load(id);
        }
        log(&format!("tab {id}: opened {shown} loaded ahead of time"));
        self.dirty = true;
        self.render();
        self.schedule_spare();
        true
    }

    /// Make a new spare webview a moment after the last one was used, when
    /// the browser is idle.
    fn schedule_spare(&mut self) {
        // Only the first window keeps a page view ready.
        if self.spare.is_some() || self.spare_pending || self.cur != 0 {
            return;
        }
        self.spare_pending = true;
        let p = self.proxy.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(1500));
            let _ = p.send_event(Ev::MakeSpare);
        });
    }

    fn make_spare(&mut self) {
        self.spare_pending = false;
        if self.spare.is_some() || self.exit.is_some() {
            return;
        }
        let slot = std::rc::Rc::new(std::cell::Cell::new(0));
        let bounds = self.content_rect();
        if let Some(v) = self.build_tab_view(slot.clone(), bounds, (255, 255, 255, 255)) {
            log("spare webview ready");
            let _ = v.evaluate_script(&self.preconnect_js());
            // Hidden and empty: let the engine keep it as small as it can.
            host::set_foreground(&v, false);
            self.spare = Some((v, slot));
            self.spare_since = Instant::now();
        }
    }

    /// Make the spare now if there isn't one (no delay: it's about to be used).
    fn warm_spare(&mut self) {
        if self.spare.is_none() && !self.spare_pending && self.cur == 0 {
            self.spare_pending = true;
            self.make_spare();
        }
    }

    /// A spare that sat unused for a minute is closed, so an idle browser
    /// doesn't keep an extra engine process. It comes back when the pointer
    /// moves to the tabs or a new tab is opened.
    fn drop_idle_spare(&mut self) {
        if self.spare.is_some() && self.prerender.is_none() && self.spare_since.elapsed() > SPARE_IDLE {
            self.spare = None;
            self.shield.borrow_mut().forget(0);
            log("spare webview unused; closed");
        }
    }

    /// Destroy a tab's webview; the tab keeps its URL and title.
    fn unload(&mut self, id: TabId) {
        self.views.remove(&id);
        self.suspended.remove(&id);
        self.shield.borrow_mut().forget(id);
        if let Some(t) = self.tabs.get_mut(id) {
            t.unloaded = true;
            t.loading = false;
            t.audible = false;
        }
    }

    /// Suspend background tabs that have been hidden for a minute (WebView2:
    /// scripts and timers stop and memory is trimmed further; skipped while a
    /// tab plays audio). Showing the tab resumes it instantly.
    fn suspend_idle_tabs(&mut self) {
        let now = now_ms();
        let active = self.tabs.active_id();
        for t in self.tabs.tabs() {
            if Some(t.id) == active || t.unloaded || t.loading || self.suspended.contains(&t.id) {
                continue;
            }
            if now.saturating_sub(t.last_active_ms) < 60_000 {
                continue;
            }
            if let Some(v) = self.views.get(&t.id)
                && host::try_suspend(v)
            {
                log(&format!("suspended tab {}", t.id));
                self.suspended.insert(t.id);
            }
        }
    }

    fn enforce_memory_policy(&mut self) {
        let idle_ms = self.settings.unload_idle_minutes * 60_000;
        let ids: Vec<TabId> = unload_candidates(
            &self.tabs,
            now_ms(),
            idle_ms,
            self.settings.max_loaded_background_tabs,
        )
        .into_iter()
        // Never cut off music or a video playing in the background.
        .filter(|id| !self.views.get(id).is_some_and(host::is_playing_audio))
        // Nor a tab being woken because the pointer is on it.
        .filter(|id| !self.prewoken.contains_key(id))
        .collect();
        for id in &ids {
            log(&format!("unloaded tab {id} to free memory"));
            self.unload(*id);
        }
        if !ids.is_empty() {
            self.render();
        }
    }

    // ------------------------------------------------------------------ tabs

    fn activate(&mut self, id: TabId) {
        if self.tabs.get(id).is_none() {
            return;
        }
        if self.tabs.active_id() != Some(id) {
            self.close_popup();
        }
        let old = self.tabs.active_id().filter(|&a| a != id);
        self.tabs.activate(id, now_ms());
        self.prewoken.remove(&id);
        if !self.views.contains_key(&id) {
            // Waking a sleeping tab takes a moment: show the tab as
            // selected right away, and keep the old page on screen until the
            // new one is there, instead of a blank area.
            self.render();
        }
        self.suspended.remove(&id);
        self.load_view(id);
        if let Some(v) = self.views.get(&id) {
            let _ = v.set_bounds(self.content_rect());
            let _ = v.set_visible(!self.palette_open);
            host::set_foreground(v, true);
            let _ = v.focus();
        }
        if let Some(v) = old.and_then(|o| self.views.get(&o)) {
            let _ = v.set_visible(false);
            host::set_foreground(v, false);
        }
        self.enforce_memory_policy();
        self.dirty = true;
        self.render();
    }

    /// Addresses handed over by a second start of the browser.
    fn open_urls(&mut self, urls: Vec<String>) {
        log(&format!("open_urls {}", urls.len()));
        let mut last = None;
        for u in &urls {
            let url = resolve_input(u, &self.settings.search_url);
            if !url.is_empty() {
                last = Some(self.tabs.open(&url, false, now_ms()));
            }
        }
        if let Some(id) = last {
            self.activate(id);
        }
        let w = &self.host.window;
        w.set_visible(true);
        if w.is_minimized() {
            w.set_minimized(false);
        }
        w.set_focus();
        self.render();
    }

    /// The pointer rests on a sleeping tab: start waking it now, so it's
    /// (nearly) ready by the time it's clicked. If it isn't clicked within
    /// 20 seconds it goes back to sleep.
    fn prewake(&mut self, id: TabId) {
        if self.tabs.active_id() == Some(id) || self.prewoken.contains_key(&id) || self.exit.is_some() {
            return;
        }
        let Some(t) = self.tabs.get(id) else { return };
        let was_unloaded = t.unloaded;
        if was_unloaded {
            if self.internal_html(&t.url).is_some() {
                return; // built-in pages open instantly anyway
            }
            self.load_view(id);
            if let Some(v) = self.views.get(&id) {
                host::set_foreground(v, true);
            }
            log(&format!("tab {id}: waking early (pointer on it)"));
        } else if let Some(v) = self.views.get(&id) {
            if self.suspended.remove(&id) {
                host::resume(v);
            }
            host::set_foreground(v, true);
        } else {
            return;
        }
        self.prewoken.insert(id, was_unloaded);
        let p = self.proxy.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(20));
            let _ = p.send_event(Ev::PrewakeExpired(id));
        });
    }

    fn prewake_expired(&mut self, id: TabId) {
        let Some(was_unloaded) = self.prewoken.remove(&id) else { return };
        if self.tabs.active_id() == Some(id) {
            return;
        }
        if was_unloaded && !self.views.get(&id).is_some_and(host::is_playing_audio) {
            self.unload(id);
            self.render();
        } else if let Some(v) = self.views.get(&id) {
            host::set_foreground(v, false);
        }
    }

    /// Check on this page in a while: if it still hasn't finished, a stuck
    /// service worker may be holding its requests.
    fn watch_load(&mut self, id: TabId) {
        self.load_gen += 1;
        let generation = self.load_gen;
        self.load_watch.insert(id, generation);
        let p = self.proxy.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(8));
            let _ = p.send_event(Ev::LoadWatch(id, generation));
        });
    }

    fn on_load_watch(&mut self, id: TabId, generation: u64) {
        if self.load_watch.get(&id) != Some(&generation) || self.sw_watch.contains_key(&id) {
            return;
        }
        let Some(v) = self.views.get(&id) else { return };
        if let Some(w) = host::SwWatch::start(v) {
            self.sw_watch.insert(id, w);
            let p = self.proxy.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(1500));
                let _ = p.send_event(Ev::SwCheck(id));
            });
        }
    }

    fn on_sw_check(&mut self, id: TabId) {
        let Some(w) = self.sw_watch.remove(&id) else { return };
        let Some(v) = self.views.get(&id) else { return };
        let n = w.finish(v);
        if n > 0 {
            log(&format!("tab {id}: page still loading; restarted {n} stuck service worker(s)"));
        }
    }

    /// Load (and, once a day, download) the phishing and malware lists.
    fn load_guard_lists(&mut self) {
        self.guard_loaded = Instant::now();
        if !self.settings.link_guard {
            return;
        }
        let p = self.proxy.clone();
        filters::guard_lists_in_background(move |list| {
            let _ = p.send_event(Ev::GuardList(list));
        });
    }

    /// The page asks about the link under the pointer; answer in the page.
    fn check_link(&self, id: TabId, m: &Value) {
        let sh = self.shield.borrow();
        if !sh.guard_on {
            return;
        }
        let (Some(n), Some(href)) = (m["n"].as_u64(), m["href"].as_str()) else { return };
        let text: String = m["text"].as_str().unwrap_or("").chars().take(300).collect();
        let Some(v) = browser_core::linkguard::analyze(href, &text, &sh.guard) else { return };
        if let Some(view) = self.views.get(&id) {
            let js = format!("window.__rbLinkVerdict&&window.__rbLinkVerdict({n},{})", json!(v));
            let _ = view.evaluate_script(&js);
        }
    }

    /// The speaker on a tab (or its menu): mute or unmute it.
    fn toggle_mute(&mut self, id: TabId) {
        let Some(t) = self.tabs.get_mut(id) else { return };
        t.muted = !t.muted;
        let muted = t.muted;
        if let Some(v) = self.views.get(&id) {
            host::set_muted(v, muted);
        }
        self.render();
    }

    fn new_tab(&mut self, url: &str, after_active: bool) -> TabId {
        let id = self.tabs.open(url, after_active, now_ms());
        self.activate(id);
        id
    }

    fn close_tab(&mut self, id: TabId) {
        log(&format!(
            "close_tab {id}: {} tabs before, active {:?}",
            self.tabs.len(),
            self.tabs.active_id()
        ));
        self.views.remove(&id);
        self.shield.borrow_mut().forget(id);
        let next = self.tabs.close(id);
        if self.tabs.is_empty() {
            // Closing the last tab closes the window, like other browsers.
            // (It used to swap in a fresh New Tab, which looked like the
            // close button did nothing.)
            self.exit = Some(false);
            return;
        }
        if let Some(n) = next {
            self.activate(n);
        }
        self.dirty = true;
        self.render();
    }

    fn navigate(&mut self, id: TabId, input: &str) {
        let url = resolve_input(input, &self.settings.search_url);
        if self.use_prerender(id, &url) {
            return;
        }
        let html = self.internal_html(&url);
        if let Some(t) = self.tabs.get_mut(id) {
            t.url = url.clone();
            if html.is_some() {
                t.title = String::new();
            }
        }
        match self.views.get(&id) {
            Some(v) => {
                let _ = match &html {
                    Some(h) => v.load_html(h),
                    None => v.load_url(&url),
                };
                let _ = v.focus();
            }
            None => self.activate(id),
        }
        self.dirty = true;
        self.render();
    }

    // -------------------------------------------------------------- commands

    fn run(&mut self, cmd: &str) {
        log(&format!("cmd {cmd}"));
        let active = self.tabs.active_id();
        match cmd {
            "new_tab" => {
                self.new_tab(NEWTAB_URL, false);
            }
            "close_tab" => {
                if let Some(id) = active {
                    self.close_tab(id)
                }
            }
            "reopen_tab" => {
                if let Some(t) = self.tabs.take_closed() {
                    let id = self.tabs.open(&t.url, true, now_ms());
                    if let Some(n) = self.tabs.get_mut(id) {
                        n.title = t.title;
                        n.zoom = t.zoom;
                    }
                    self.activate(id);
                }
            }
            "duplicate_tab" => {
                if let Some(url) = self.tabs.active().map(|t| t.url.clone()) {
                    self.new_tab(&url, true);
                }
            }
            "next_tab" | "prev_tab" => {
                if let Some(id) = self.tabs.cycle(if cmd == "next_tab" { 1 } else { -1 }) {
                    self.activate(id)
                }
            }
            "tab_last" => {
                if let Some(id) = self.tabs.nth(usize::MAX) {
                    self.activate(id)
                }
            }
            c if c.starts_with("tab_") => {
                if let Some(id) = c[4..]
                    .parse::<usize>()
                    .ok()
                    .and_then(|n| self.tabs.nth(n.saturating_sub(1)))
                {
                    self.activate(id)
                }
            }
            "focus_url" => {
                let _ = self.chrome.focus();
                let _ = self.chrome.evaluate_script("K.focusUrl()");
            }
            "palette" => {
                let _ = self.chrome.focus();
                let _ = self.chrome.evaluate_script("K.openPalette()");
            }
            "reload" | "hard_reload" => match self.active_view() {
                Some(v) => {
                    // A page that never loaded (blank) has nothing to reload:
                    // load the tab's address instead.
                    let shown = v.url().unwrap_or_default();
                    let want = self.tabs.active().map(|t| t.url.clone()).unwrap_or_default();
                    if is_blank(&shown) && want.starts_with("http") {
                        let _ = v.load_url(&want);
                    } else {
                        let _ = v.reload();
                    }
                }
                None => {
                    if let Some(id) = active {
                        self.activate(id)
                    }
                }
            },
            "stop" => {
                if let Some(v) = self.active_view() {
                    let _ = v.evaluate_script("window.stop()");
                }
            }
            "back" => {
                if let Some(v) = self.active_view() {
                    let _ = v.go_back();
                }
            }
            "forward" => {
                if let Some(v) = self.active_view() {
                    let _ = v.go_forward();
                }
            }
            "home" => {
                if let Some(id) = active {
                    self.navigate(id, NEWTAB_URL)
                }
            }
            "zoom_in" | "zoom_out" | "zoom_reset" => {
                if let Some(id) = active {
                    let cur = self.tabs.get(id).map(|t| t.zoom).unwrap_or(1.0);
                    let z = match cmd {
                        "zoom_in" => ZOOM_STEPS
                            .iter()
                            .copied()
                            .find(|s| *s > cur + 0.001)
                            .unwrap_or(cur),
                        "zoom_out" => ZOOM_STEPS
                            .iter()
                            .rev()
                            .copied()
                            .find(|s| *s < cur - 0.001)
                            .unwrap_or(cur),
                        _ => 1.0,
                    };
                    if let Some(t) = self.tabs.get_mut(id) {
                        t.zoom = z;
                    }
                    if let Some(v) = self.views.get(&id) {
                        let _ = v.zoom(z);
                    }
                    self.render();
                }
            }
            "devtools" => {
                if let Some(v) = self.active_view() {
                    v.open_devtools();
                }
            }
            "fullscreen" => {
                self.fullscreen = !self.fullscreen;
                self.host
                    .window
                    .set_fullscreen(self.fullscreen.then_some(Fullscreen::Borderless(None)));
                let _ = self
                    .chrome
                    .evaluate_script(&format!("K.fullscreen({})", self.fullscreen));
                self.layout();
            }
            "pin_tab" => {
                if let Some(id) = active {
                    self.tabs.toggle_pin(id);
                    self.dirty = true;
                    self.render();
                }
            }
            "unload_background" => {
                let ids: Vec<_> = self
                    .tabs
                    .tabs()
                    .iter()
                    .filter(|t| Some(t.id) != active && !t.unloaded)
                    .map(|t| t.id)
                    .collect();
                for id in ids {
                    self.unload(id);
                }
                self.render();
            }
            "toggle_theme" => {
                self.settings.theme = if self.settings.theme == "light" {
                    "dark"
                } else {
                    "light"
                }
                .into();
                self.engine.dark = self.settings.theme != "light";
                let _ = self.settings.save(&self.paths.settings);
                self.render();
            }
            "toggle_gpu" => {
                self.settings.hardware_acceleration = !self.settings.hardware_acceleration;
                let _ = self.settings.save(&self.paths.settings);
                self.exit = Some(true);
            }
            "clear_cache" => {
                // The engine holds the cache open, so it is emptied on the
                // way back up, before any webview exists.
                let _ = std::fs::write(clear_cache_marker(), b"");
                self.exit = Some(true);
            }
            "restart" => self.exit = Some(true),
            "shield_site" => {
                // Turn blocking off/on for the current site, then reload it.
                let key = self
                    .tabs
                    .active()
                    .and_then(|t| browser_core::privacy::site_key(&t.url));
                if let Some(k) = key {
                    let list = &mut self.settings.blocking_off_sites;
                    if let Some(i) = list.iter().position(|s| *s == k) {
                        list.remove(i);
                    } else {
                        list.push(k);
                    }
                    self.shield.borrow_mut().off_sites = list.iter().cloned().collect();
                    let _ = self.settings.save(&self.paths.settings);
                    if let Some(v) = self.active_view() {
                        let _ = v.reload();
                    }
                    self.render();
                }
            }
            "shield_global" => {
                self.settings.block_ads = !self.settings.block_ads;
                self.shield.borrow_mut().block_ads = self.settings.block_ads;
                let _ = self.settings.save(&self.paths.settings);
                if let Some(v) = self.active_view() {
                    let _ = v.reload();
                }
                self.render();
            }
            "anti_tracking" => {
                self.settings.anti_tracking = !self.settings.anti_tracking;
                let _ = self.settings.save(&self.paths.settings);
                self.exit = Some(true);
            }
            "tracking_strict" => {
                let strict = self.settings.tracking_prevention == "strict";
                self.settings.tracking_prevention =
                    if strict { "balanced" } else { "strict" }.into();
                let _ = self.settings.save(&self.paths.settings);
                self.exit = Some(true);
            }
            "update_filters" => self.update_filters(),
            "check_updates" => self.check_updates(true),
            "show_update" => {
                if let Some(a) = &self.update {
                    let c = json!({
                        "title": format!("Rust Browser {} is available", a.version),
                        "sub": format!("You have {}. Here's what changes:", updater::CURRENT),
                        "md": a.notes, "mode": "update",
                    });
                    let _ = self.chrome.focus();
                    let _ = self.chrome.evaluate_script(&format!("K.changelog({c})"));
                }
            }
            "changelog" => self.show_whats_new(false),
            "options" => self.open_internal(OPTIONS_URL),
            "history" => self.open_internal(HISTORY_URL),
            "bookmarks" => self.open_internal(BOOKMARKS_URL),
            "bookmark" => self.toggle_bookmark(),
            "bitwarden" => self.toggle_popup(),
            "bitwarden_reinstall" => self.start_bitwarden(true),
            "bookmarks_bar" => self.set_option("show_bookmarks_bar", json!(!self.settings.show_bookmarks_bar)),
            "feedback" => {
                let _ = self.chrome.evaluate_script("K.feedback()");
            }
            "dashboard" => {
                if self.fleet.is_server() {
                    ensure_server_running(&self.exe, &self.fleet);
                    let url = self.fleet.dashboard_url();
                    self.new_tab(&url, true);
                }
            }
            "install_update" => self.install_update(),
            "clear_history" => {
                self.history.clear();
                let _ = self.history.save(&self.paths.history);
            }
            "pick_download_dir" | "pick_cache_dir" => {
                let owner = {
                    use tao::platform::windows::WindowExtWindows;
                    self.host.window.hwnd()
                };
                let (key, title, start) = if cmd == "pick_download_dir" {
                    let d = downloads::folder(&self.settings.download_dir).unwrap_or_else(downloads::default_folder);
                    ("download_dir", "Choose the download folder", d)
                } else {
                    ("cache_dir", "Choose the site cache folder", self.engine.cache_dir.clone())
                };
                if let Some(p) = downloads::pick_folder(owner, title, Some(&start)) {
                    self.set_option(key, json!(p.display().to_string()));
                }
            }
            "make_default" => {
                default_browser::register(&self.exe);
                default_browser::open_settings();
            }
            "open_settings" => {
                if !self.paths.settings.exists() {
                    let _ = self.settings.save(&self.paths.settings);
                }
                open_with_os(&self.paths.settings);
            }
            other => eprintln!("rust-browser: unknown command {other}"),
        }
    }

    // ------------------------------------------------------------ UI bridge

    fn render(&self) {
        if !self.chrome_ready {
            return;
        }
        let active = self.tabs.active();
        let (can_back, can_fwd) = self
            .active_view()
            .map(|v| {
                (
                    v.can_go_back().unwrap_or(false),
                    v.can_go_forward().unwrap_or(false),
                )
            })
            .unwrap_or((false, false));
        let tabs: Vec<Value> = self
            .tabs
            .tabs()
            .iter()
            .map(|t| {
                json!({ "id": t.id, "title": t.title, "url": t.url, "pinned": t.pinned,
                        "unloaded": t.unloaded, "loading": t.loading, "island": t.island,
                        "audible": t.audible, "muted": t.muted, "capture": t.capture })
            })
            .collect();
        let state = json!({
            "tabs": tabs,
            "islands": self.tabs.islands(),
            "downloads": self.downloads.iter().take(10).map(|d| json!({
                "key": d.key, "state": d.state, "received": d.received, "total": d.total,
                "name": d.path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(),
            })).collect::<Vec<_>>(),
            "menu": self.menu.is_some(),
            "active": self.tabs.active_id(),
            "url": active.map(|t| t.url.as_str()).unwrap_or(""),
            "zoom": active.map(|t| t.zoom).unwrap_or(1.0),
            "canBack": can_back, "canFwd": can_fwd,
            "theme": self.settings.theme, "accent": self.settings.accent,
            "gpu": self.settings.hardware_acceleration, "cacheMb": self.settings.cache_size_mb,
            "shield": self.shield_state(),
            "version": updater::CURRENT,
            "update": self.update.as_ref().map(|a| json!({ "version": a.version, "notes": a.notes })),
            "updateState": self.update_state,
            "maximized": self.host.window.is_maximized(),
            "bookmarked": active.is_some_and(|t| self.bookmarks.contains(&t.url)),
            "bmBar": self.bm_bar_visible(),
            "bw": self.bitwarden_state(),
            "bookmarks": self.bookmarks.items().iter().take(100)
                .map(|b| json!({ "id": b.id, "url": b.url, "title": b.title }))
                .collect::<Vec<_>>(),
            "fleet": json!({
                "mode": self.fleet.mode,
                "server": self.reporter.as_ref().map(|r| r.server()).unwrap_or(""),
                "connected": self.reporter.as_ref().is_some_and(|r| r.connected()),
            }),
        });
        log(&format!(
            "render: {} tabs, active {:?}",
            self.tabs.len(),
            self.tabs.active_id()
        ));
        if let Err(e) = self.chrome.evaluate_script(&format!("K.render({state})")) {
            log(&format!("render failed: {e}"));
        }
    }

    fn on_chrome(&mut self, msg: &str) {
        if !msg.contains("\"hist\"") {
            log(&format!("ui: {}", &msg[..msg.len().min(300)]));
        }
        let Ok(m) = serde_json::from_str::<Value>(msg) else {
            return;
        };
        let id = m["id"].as_u64();
        match m["t"].as_str().unwrap_or("") {
            "ready" => {
                log("ui ready");
                // The window stays hidden until the UI has painted, so it never
                // flashes white or empty on startup.
                self.host.window.set_visible(true);
                self.chrome_ready = true;
                self.render();
                if std::mem::take(&mut self.whats_new_pending) {
                    self.show_whats_new(true);
                }
                self.send_predictions();
            }
            "cmd" => self.run(m["c"].as_str().unwrap_or("")),
            "pop_close" => self.close_popup(),
            "site_menu" => {
                let url = self.tabs.active().map(|t| t.url.clone()).unwrap_or_default();
                if let Some(origin) = perms::origin_of(&url) {
                    self.list_perms(Some((origin, m["x"].as_f64().unwrap_or(0.0))));
                }
            }
            "tab_tear" => {
                if let Some(id) = id {
                    self.tear = Some((id, m["x"].as_f64().unwrap_or(100.0), m["y"].as_f64().unwrap_or(100.0)));
                }
            }
            "tab_menu" => {
                if let Some(id) = id {
                    self.tab_menu(id, m["x"].as_f64().unwrap_or(0.0));
                }
            }
            "dl_menu" => self.downloads_menu(m["x"].as_f64().unwrap_or(0.0)),
            "tab_hover" => {
                if let Some(id) = m["id"].as_u64() {
                    self.prewake(id as TabId);
                }
            }
            "bm_more" => self.bookmarks_menu(m["from"].as_u64().unwrap_or(0) as usize, m["x"].as_f64().unwrap_or(0.0)),
            "island_toggle" => {
                if let Some(i) = m["island"].as_u64() {
                    self.close_popup();
                    self.toggle_island(i as u32);
                }
            }
            "island_drop" => {
                if let (Some(id), Some(i)) = (id, m["island"].as_u64()) {
                    self.tabs.add_to_island(id, i as u32);
                    self.dirty = true;
                    self.render();
                }
            }
            "island_menu" => {
                if let Some(i) = m["island"].as_u64() {
                    self.island_menu(i as u32, m["x"].as_f64().unwrap_or(0.0), false);
                }
            }
            "go" => {
                if let Some(a) = self.tabs.active_id() {
                    self.navigate(a, m["q"].as_str().unwrap_or(""));
                }
            }
            "activate" => {
                if let Some(id) = id {
                    self.activate(id)
                }
            }
            "close" => {
                if let Some(id) = id {
                    self.close_tab(id)
                }
            }
            "mute" => {
                if let Some(id) = id {
                    self.toggle_mute(id)
                }
            }
            "pin" => {
                if let Some(id) = id {
                    self.tabs.toggle_pin(id);
                    self.dirty = true;
                    self.render();
                }
            }
            "move" => {
                if let (Some(id), Some(to)) = (id, m["to"].as_u64()) {
                    if self.tabs.get(id).is_none() {
                        // Dropped here from another window.
                        self.take_tab_from(id, to as usize);
                        return;
                    }
                    self.tabs.move_to(id, to as usize);
                    self.dirty = true;
                    self.render();
                }
            }
            "palette" => {
                self.palette_open = m["open"].as_bool().unwrap_or(false);
                if self.palette_open {
                    self.close_popup();
                }
                self.layout();
                if self.palette_open {
                    let dir = self.engine.cache_dir.clone();
                    let p = self.proxy.clone();
                    std::thread::spawn(move || {
                        let _ = p.send_event(Ev::CacheUsage(browser_core::cache::dir_size(&dir)));
                    });
                }
            }
            "cache_size" => {
                if let Some(mb) = browser_core::cache::parse_size_mb(m["v"].as_str().unwrap_or(""))
                    && mb != self.settings.cache_size_mb
                {
                    self.settings.cache_size_mb = mb;
                    let _ = self.settings.save(&self.paths.settings);
                    self.exit = Some(true);
                }
            }
            "hist" => {
                let q = m["q"].as_str().unwrap_or("");
                let hits: Vec<Value> = self
                    .history
                    .search(q, 20, now_ms())
                    .into_iter()
                    .map(|e| json!({ "url": e.url, "title": e.title }))
                    .collect();
                let _ = self
                    .chrome
                    .evaluate_script(&format!("K.hist({})", Value::Array(hits)));
            }
            "focus_page" => {
                if let Some(v) = self.active_view() {
                    let _ = v.focus();
                }
            }
            "bm_open" => {
                let here = self.tabs.active_id();
                self.open_from(here, m["url"].as_str().unwrap_or(""), m["tab"].as_bool().unwrap_or(false));
            }
            // The address bar predicts a site: look its address up now.
            "prewarm" => {
                let host = m["host"].as_str().unwrap_or("").to_string();
                self.prewarm.warm(&host);
                if self.spare.is_none() {
                    self.warm_spare();
                }
                self.preconnect(&host);
                self.maybe_prerender(&host);
            }
            // The pointer is over the tab strip: a new tab or a sleeping tab
            // is likely next, so have a spare page view ready.
            "warm" => self.warm_spare(),
            "feedback" => self.feedback(
                m["kind"].as_str().unwrap_or("bug"),
                m["title"].as_str().unwrap_or(""),
                m["text"].as_str().unwrap_or(""),
                m["sys"].as_bool().unwrap_or(true),
            ),
            // Title bar: the window has no system frame, the UI draws it.
            "win" => {
                use tao::window::ResizeDirection as D;
                let w = &self.host.window;
                match m["a"].as_str().unwrap_or("") {
                    "min" => w.set_minimized(true),
                    "max" => w.set_maximized(!w.is_maximized()),
                    "close" => self.exit = Some(false),
                    "drag" => {
                        let _ = w.drag_window();
                    }
                    "resize" if !w.is_maximized() => {
                        let d = match m["d"].as_str().unwrap_or("") {
                            "nw" => D::NorthWest,
                            "ne" => D::NorthEast,
                            _ => D::North,
                        };
                        let _ = w.drag_resize_window(d);
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn on_page(&mut self, id: TabId, ev: PageEv) {
        if self.tabs.get(id).is_none() {
            return;
        }
        match ev {
            PageEv::Shortcut(c) => {
                if self.tabs.active_id() != Some(id) {
                    return;
                }
                if c == "escape" {
                    self.close_popup();
                } else {
                    self.run(c);
                }
            }
            PageEv::Ipc(src, body) => {
                let Ok(m) = serde_json::from_str::<Value>(&body) else {
                    return;
                };
                // Websites can post messages too. Only the browser's own pages
                // (inline HTML, never a web address) may use the internal-page
                // messages below, and only while that tab shows one.
                let own_page = is_own_page_source(&src)
                    && self.tabs.get(id).is_some_and(|t| is_internal(&t.url));
                match m["t"].as_str() {
                    // Mouse back/forward buttons: the only commands any page may send.
                    Some("cmd") if self.tabs.active_id() == Some(id) => {
                        let c = m["c"].as_str().unwrap_or("");
                        if matches!(c, "back" | "forward") {
                            self.run(c);
                        }
                    }
                    // A click in the page closes a menu, but a permission
                    // prompt waits for an answer.
                    Some("pop_close") if self.perm_prompt.is_none() => self.close_popup(),
                    // Camera / microphone in use (1 camera, 2 microphone).
                    Some("capture") => {
                        let c = (m["c"].as_u64().unwrap_or(0) & 3) as u8;
                        if let Some(t) = self.tabs.get_mut(id)
                            && t.capture != c
                        {
                            t.capture = c;
                            self.render();
                        }
                    }
                    // The next new tab from this page should open in the background.
                    Some("bg_link") => self.bg_click = Some((id, std::time::Instant::now())),
                    // Where the page's song or video is.
                    Some("media") => {
                        let (Some(url), Some(time)) = (m["url"].as_str(), m["time"].as_f64()) else { return };
                        if let Some(t) = self.tabs.get_mut(id)
                            && url.starts_with("http")
                            && url.len() < 4096
                            && time.is_finite()
                        {
                            t.media = (time >= 5.0).then(|| (url.to_string(), time.min(1.0e6)));
                        }
                    }
                    // Pointing at a link: is it what it says?
                    Some("link") => self.check_link(id, &m),
                    // The warning page for a blocked site (shown only in its tab).
                    Some(g @ ("guard_go" | "guard_close"))
                        if is_own_page_source(&src) && self.guard_pages.contains_key(&id) =>
                    {
                        let url = self.guard_pages.remove(&id).unwrap_or_default();
                        if g == "guard_close" {
                            self.close_tab(id);
                        } else {
                            if let Some(h) = browser_core::prewarm::clean_host(&url) {
                                self.shield.borrow_mut().guard_allowed.insert(h);
                            }
                            log("blocked site opened anyway");
                            if let Some(v) = self.views.get(&id) {
                                let _ = v.load_url(&url);
                            }
                        }
                    }
                    // Class names / ids found on the page: hide generic ad slots.
                    Some("cosmetic") => {
                        let list = |k: &str| -> Vec<String> {
                            m[k].as_array()
                                .map(|a| {
                                    a.iter()
                                        .filter_map(|v| v.as_str().map(String::from))
                                        .take(5000)
                                        .collect()
                                })
                                .unwrap_or_default()
                        };
                        let url = self.tabs.get(id).map(|t| t.url.clone()).unwrap_or_default();
                        let css = {
                            let s = self.shield.borrow();
                            if !s.active_for(id) {
                                return;
                            }
                            s.filters
                                .generic_hide_css(&url, &list("classes"), &list("ids"))
                        };
                        if let (Some(css), Some(v)) = (css, self.views.get(&id)) {
                            let _ = v.evaluate_script(&shield::cosmetic_js(&css, "generic"));
                        }
                    }
                    // Searches from the built-in new-tab page. Web pages can't
                    // use this to navigate other tabs.
                    Some("go") if own_page && self.tabs.get(id).is_some_and(|t| t.url == NEWTAB_URL) => {
                        self.navigate(id, m["q"].as_str().unwrap_or(""))
                    }
                    // The new-tab page's offer to import bookmarks.
                    Some(k @ ("nt_import" | "nt_import_no")) if own_page && self.tabs.get(id).is_some_and(|t| t.url == NEWTAB_URL) => {
                        if k == "nt_import" {
                            self.open_import();
                        } else {
                            self.settings.import_offered = true;
                            let _ = self.settings.save(&self.paths.settings);
                        }
                    }
                    // The Bookmarks page.
                    Some(kind) if own_page && self.tabs.get(id).is_some_and(|t| t.url == BOOKMARKS_URL) => match kind {
                        "bm_list" => self.send_bookmarks(id, m["q"].as_str().unwrap_or("")),
                        "bm_import_list" => {
                            self.import_sources = detect_imports();
                            let list: Vec<Value> = self.import_sources.iter().map(|s| json!({ "name": s.name, "count": s.count })).collect();
                            if let Some(v) = self.views.get(&id) {
                                let _ = v.evaluate_script(&format!("window.BM && BM.sources({})", Value::Array(list)));
                            }
                        }
                        "bm_import" => {
                            if let Some(src) = m["i"].as_u64().and_then(|i| self.import_sources.get(i as usize)).cloned() {
                                self.import_bookmarks(id, &src);
                            }
                        }
                        "bm_import_file" => {
                            let owner = {
                                use tao::platform::windows::WindowExtWindows;
                                self.host.window.hwnd()
                            };
                            if let Some(path) = downloads::open_dialog(owner, "Import bookmarks", "Bookmarks file (*.html)\0*.html;*.htm\0All files\0*.*") {
                                let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                                let src = browser_core::import::Source { name, kind: browser_core::import::Kind::Html, path, count: 0 };
                                self.import_bookmarks(id, &src);
                            }
                        }
                        "bm_remove" => {
                            if self.bookmarks.remove(m["id"].as_u64().unwrap_or(0)) {
                                self.bookmarks_changed();
                            }
                        }
                        "bm_rename" => {
                            if self.bookmarks.rename(m["id"].as_u64().unwrap_or(0), m["title"].as_str().unwrap_or("")) {
                                self.bookmarks_changed();
                            }
                        }
                        "bm_move" => {
                            self.bookmarks.move_to(m["id"].as_u64().unwrap_or(0), m["to"].as_u64().unwrap_or(0) as usize);
                            self.bookmarks_changed();
                        }
                        "bm_open" => {
                            let url = m["url"].as_str().unwrap_or("").to_string();
                            self.open_from(Some(id), &url, m["tab"].as_bool().unwrap_or(false));
                        }
                        _ => {}
                    },
                    // The History page. Web pages can't read or change history.
                    Some(kind) if own_page && self.tabs.get(id).is_some_and(|t| t.url == HISTORY_URL) => match kind {
                        "hist_list" => self.send_history(id, m["q"].as_str().unwrap_or("")),
                        "hist_remove" => {
                            if self.history.remove(m["url"].as_str().unwrap_or("")) {
                                self.history_rev += 1;
                                self.dirty = true;
                            }
                        }
                        "hist_clear" => {
                            self.history.clear();
                            self.history_rev += 1;
                            self.dirty = true;
                            self.send_history(id, "");
                        }
                        "hist_open" => {
                            let url = m["url"].as_str().unwrap_or("").to_string();
                            if url.starts_with("http") || url.starts_with("file:") {
                                if m["tab"].as_bool().unwrap_or(false) {
                                    // Opens in the background, loaded when clicked.
                                    self.tabs.open(&url, true, now_ms());
                                    self.dirty = true;
                                    self.render();
                                } else {
                                    self.navigate(id, &url);
                                }
                            }
                        }
                        _ => {}
                    },
                    // The Options page. Web pages can't change settings.
                    Some(kind) if own_page && self.tabs.get(id).is_some_and(|t| t.url == OPTIONS_URL) => match kind {
                        "set" => self.set_option(m["k"].as_str().unwrap_or(""), m["v"].clone()),
                        "opt_ready" => {
                            let dir = self.engine.cache_dir.clone();
                            let p = self.proxy.clone();
                            std::thread::spawn(move || {
                                let _ = p.send_event(Ev::CacheUsage(browser_core::cache::dir_size(&dir)));
                            });
                        }
                        "perm_list" => self.list_perms(None),
                        "perm_reset" => {
                            let (origin, kind) = (m["origin"].as_str().unwrap_or(""), m["kind"].as_str().unwrap_or(""));
                            self.reset_perms(origin, kind);
                        }
                        "opt_cmd" => {
                            let c = m["c"].as_str().unwrap_or("").to_string();
                            if matches!(
                                c.as_str(),
                                "restart" | "clear_history" | "clear_cache" | "update_filters"
                                    | "check_updates" | "changelog" | "open_settings" | "dashboard"
                                    | "bitwarden_reinstall" | "make_default" | "pick_download_dir"
                                    | "pick_cache_dir"
                            ) {
                                self.run(&c);
                                self.refresh_options();
                            }
                        }
                        _ => {}
                    },
                    _ => {}
                }
            }
            PageEv::Dangerous(url) => {
                log(&format!("tab {id}: stopped a listed site"));
                self.first_load.remove(&id);
                self.guard_pages.insert(id, url.clone());
                if let Some(t) = self.tabs.get_mut(id) {
                    t.url = url.clone();
                    t.title = "Dangerous site blocked".into();
                    t.loading = false;
                }
                if let Some(v) = self.views.get(&id) {
                    let _ = v.load_html(&guard_page(&url));
                }
                self.render();
            }
            // A new tab opened for a download stays blank. That is expected,
            // so don't load the address again (which downloads it twice).
            PageEv::Downloading => {
                self.first_load.remove(&id);
            }
            PageEv::Perm(req) => self.on_perm_request(id, req),
            PageEv::Audio(playing) => {
                if let Some(t) = self.tabs.get_mut(id)
                    && t.audible != playing
                {
                    t.audible = playing;
                    self.render();
                }
            }
            PageEv::Title(title) => {
                let t = self.tabs.get_mut(id).unwrap();
                if t.url == NEWTAB_URL {
                    return;
                }
                t.title = title.clone();
                let url = t.url.clone();
                self.history.set_title(&url, &title);
                self.dirty = true;
                self.render();
            }
            PageEv::Redirect(url) => {
                if let Some(v) = self.views.get(&id) {
                    let _ = v.load_url(&url);
                }
            }
            PageEv::Load { started, url } => {
                // A tab's first page can be cancelled while the engine is still
                // starting up, leaving it blank. Load it once more.
                if !started && self.first_load.remove(&id) && is_blank(&url) {
                    let want = self.tabs.get(id).map(|t| t.url.clone()).unwrap_or_default();
                    if want.starts_with("http") || want.starts_with("file:") {
                        log(&format!("tab {id}: first load came up blank, retrying"));
                        if let Some(v) = self.views.get(&id) {
                            let _ = v.load_url(&want);
                        }
                        return;
                    }
                }
                if !started && !is_blank(&url) {
                    self.first_load.remove(&id);
                }
                if started && let Some(t) = self.tabs.get_mut(id) {
                    t.capture = 0;
                }
                if started && url.starts_with("http") {
                    self.guard_pages.remove(&id);
                    self.watch_load(id);
                }
                if !started {
                    self.load_watch.remove(&id);
                }
                if !started
                    && url.starts_with("http")
                    && let Some(t) = self.resume_media.remove(&id)
                    && let Some(v) = self.views.get(&id)
                {
                    log(&format!("tab {id}: continuing media at {t}s"));
                    let _ = v.evaluate_script(&resume_media_js(t));
                }
                if url.starts_with("http") {
                    // (The navigation hook already recorded the page.)
                    self.apply_cosmetics(id, &url);
                    if !started
                        && self.shield.borrow().active_for(id)
                        && let Some(v) = self.views.get(&id)
                    {
                        let _ = v.evaluate_script(shield::COLLECT_JS);
                    }
                }
                let t = self.tabs.get_mut(id).unwrap();
                t.loading = started;
                // The new-tab page is inline HTML; keep showing our own URL for it.
                let internal =
                    url.is_empty() || url.starts_with("about:") || url.starts_with("data:");
                // A blank page never replaces a web address either: the
                // address bar keeps showing what the tab is for.
                if !(internal && (is_internal(&t.url) || t.url.starts_with("http"))) {
                    t.url = url.clone();
                }
                if !started {
                    log(&format!(
                        "page loaded in tab {id}: {}",
                        &url[..url.len().min(80)]
                    ));
                }
                if !started && !internal {
                    if let Some(r) = &self.reporter {
                        r.report(&url, &t.title, now_ms());
                    }
                    self.history.visit(&url, now_ms());
                    self.history_rev += 1;
                }
                self.dirty = true;
                self.render();
            }
            PageEv::Url(url, same_doc) => {
                let Some(t) = self.tabs.get_mut(id) else { return };
                // Internal pages and the new-tab page keep their own address.
                if !url.starts_with("http") && !url.starts_with("file:") || t.url == url {
                    return;
                }
                t.url = url.clone();
                // A page that changed its own address (no load follows) is a
                // visit too, like in other browsers.
                if same_doc {
                    self.shield.borrow_mut().page_urls.insert(id, url.clone());
                    if let Some(r) = &self.reporter {
                        r.report(&url, &t.title, now_ms());
                    }
                    self.history.visit(&url, now_ms());
                    self.history_rev += 1;
                }
                self.dirty = true;
                self.render();
            }
            PageEv::NewWindow(url) => {
                if url.is_empty() || url.starts_with("javascript:") || self.extension_window(&url) {
                    return;
                }
                // A middle-click or Ctrl+click on a link just before: open the
                // tab in the background, asleep until it is clicked.
                let background = self
                    .bg_click
                    .take()
                    .is_some_and(|(tab, at)| tab == id && at.elapsed() < Duration::from_secs(2));
                if background {
                    self.open_background(&url);
                } else {
                    self.new_tab(&url, true);
                }
            }
        }
    }

    fn shield_state(&self) -> Value {
        let s = self.shield.borrow();
        let id = self.tabs.active_id().unwrap_or(0);
        let url = self.tabs.active().map(|t| t.url.as_str()).unwrap_or("");
        let site = browser_core::privacy::site_key(url).filter(|_| url.starts_with("http"));
        json!({
            "global": s.block_ads,
            "site": site,
            "siteOff": site.as_ref().is_some_and(|k| s.off_sites.contains(k)),
            "blocked": s.blocked.get(&id).copied().unwrap_or(0),
            "ready": s.filters.is_ready(),
            "antiTracking": s.anti_tracking,
            "strict": self.settings.tracking_prevention == "strict",
        })
    }

    fn update_repo(&self) -> String {
        let r = self.settings.update_repo.trim();
        if r.is_empty() {
            updater::DEFAULT_REPO.to_string()
        } else {
            r.to_string()
        }
    }

    fn check_updates(&mut self, manual: bool) {
        self.last_update_check = Instant::now();
        let repo = self.update_repo();
        let p = self.proxy.clone();
        std::thread::spawn(move || {
            let result = updater::check(&repo);
            let _ = p.send_event(Ev::UpdateChecked { result, manual });
        });
    }

    fn on_update_checked(
        &mut self,
        result: Result<Option<browser_core::update::Available>, String>,
        manual: bool,
    ) {
        match result {
            Ok(Some(a)) => {
                log(&format!("update available: {}", a.version));
                self.update = Some(a);
                self.update_state = "available".into();
            }
            Ok(None) => {
                log("no update");
                if manual {
                    self.update_state = format!("latest:{}", updater::CURRENT);
                }
            }
            Err(e) => {
                log(&format!("update check failed: {e}"));
                if manual {
                    self.update_state = format!("error: {e}");
                }
            }
        }
        self.render();
    }

    /// `after_update`: the first start of a new version ("What's new").
    fn show_whats_new(&self, after_update: bool) {
        let v = updater::CURRENT;
        let (title, sub, md) = if after_update {
            // Everything since the version you updated from (0.3 -> 0.7
            // shows 0.7, 0.6, 0.5 and 0.4).
            let from = &self.whats_new_from;
            let md = browser_core::changelog::between(CHANGELOG_MD, from, v);
            let several = md.matches("\n## ").count() > 0;
            (
                format!("Updated to Rust Browser {v}"),
                if several && !from.is_empty() {
                    format!("Here's everything new since version {from}.")
                } else {
                    "Here's what's new in this version.".to_string()
                },
                md,
            )
        } else {
            (
                format!("Rust Browser {v}"),
                "Changelog".to_string(),
                browser_core::changelog::from(CHANGELOG_MD, v),
            )
        };
        let c = json!({ "title": title, "sub": sub, "md": md, "mode": "info" });
        let _ = self.chrome.focus();
        let _ = self.chrome.evaluate_script(&format!("K.changelog({c})"));
    }

    fn install_update(&mut self) {
        let Some(a) = self.update.clone() else { return };
        self.update_state = "installing".into();
        self.render();
        let (exe, p) = (self.exe.clone(), self.proxy.clone());
        std::thread::spawn(move || {
            let r = updater::install(&a, &exe);
            let _ = p.send_event(Ev::UpdateInstalled(r));
        });
    }

    fn update_filters(&mut self) {
        self.last_filter_check = std::time::Instant::now();
        let p = self.proxy.clone();
        filters::update_in_background(move |bytes| {
            let _ = p.send_event(Ev::FiltersUpdated(bytes));
        });
    }

    /// A request was blocked. The toolbar's counter is updated at most four
    /// times a second: ad-heavy pages block hundreds of requests while they
    /// load, and updating the toolbar for each one slowed the page down.
    fn on_blocked(&mut self, tab: TabId) {
        if !self.chrome_ready || self.tabs.active_id() != Some(tab) || self.blocked_flush_pending {
            return;
        }
        self.blocked_flush_pending = true;
        let p = self.proxy.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(250));
            let _ = p.send_event(Ev::FlushBlocked);
        });
    }

    fn flush_blocked(&mut self) {
        self.blocked_flush_pending = false;
        if let Some(tab) = self.tabs.active_id() {
            let n = self.shield.borrow().blocked.get(&tab).copied().unwrap_or(0);
            let _ = self.chrome.evaluate_script(&format!("K.blocked({n})"));
        }
    }

    /// Hide the ad boxes this site's rules name.
    fn apply_cosmetics(&self, id: TabId, url: &str) {
        let css = {
            let s = self.shield.borrow();
            if !s.active_for(id) {
                return;
            }
            s.filters.hide_css(url)
        };
        if let (Some(css), Some(v)) = (css, self.views.get(&id)) {
            let _ = v.evaluate_script(&shield::cosmetic_js(&css, "site"));
        }
    }

    /// Send the address bar its prediction list (your sites, then popular).
    fn send_predictions(&mut self) {
        if !self.chrome_ready {
            return;
        }
        self.sent_rev = self.history_rev;
        let list = browser_core::popular::candidates(&self.history, 2000);
        let _ = self
            .chrome
            .evaluate_script(&format!("K.predictions({})", json!(list)));
    }

    fn on_cache_usage(&mut self, used: u64) {
        self.cache_used = Some(used);
        self.refresh_options();
        let info = json!({
            "usedMb": (used as f64 / 1_048_576.0).round(),
            "limitMb": self.settings.cache_size_mb,
            "dir": self.engine.cache_dir.display().to_string(),
            "gpu": self.settings.hardware_acceleration,
        });
        let _ = self.chrome.evaluate_script(&format!("K.cacheInfo({info})"));
    }

    fn on_tick(&mut self) {
        self.save_placement();
        if self.last_filter_check.elapsed() > Duration::from_secs(6 * 3600)
            && filters::needs_update()
        {
            self.update_filters();
        }
        // Look for a new version every hour while the browser is open (not
        // while one is being installed).
        if self.settings.check_for_updates
            && self.last_update_check.elapsed() >= UPDATE_EVERY
            && self.update_state != "installing"
        {
            self.check_updates(false);
        }
        if self.history_rev != self.sent_rev {
            self.send_predictions();
        }
        self.each_window(|a| {
            a.enforce_memory_policy();
            a.suspend_idle_tabs();
        });
        self.focus_win(0);
        self.drop_idle_spare();
        if self.guard_loaded.elapsed() > Duration::from_secs(24 * 3600) {
            self.load_guard_lists();
        }
        if self.dirty {
            self.save();
        }
    }

    fn save(&mut self) {
        self.dirty = false;
        if self.private() {
            // Privacy mode: nothing about browsing is written to disk.
            self.forget_saved_browsing();
            return;
        }
        let mut all: Vec<(usize, Session)> = vec![(self.cur, Session::of(&self.tabs))];
        all.extend(self.others.iter().map(|(n, w)| (*n, Session::of(&w.tabs))));
        all.sort_by_key(|(n, _)| *n);
        let mut it = all.into_iter().map(|(_, s)| s);
        let mut s = it.next().unwrap_or_default();
        s.windows = it.filter(|w| !w.tabs.is_empty()).collect();
        if let Ok(bytes) = serde_json::to_vec(&s) {
            let _ = browser_core::write_atomic(&self.paths.session, &bytes);
        }
        let _ = self.history.save(&self.paths.history);
    }
}

/// Privacy mode keeps tabs and history only in memory. When the browser
/// restarts itself (a settings change or an update) they are handed to the
/// new instance through a file that it reads once and deletes.
struct PrivateHandoff {
    session: Session,
    history: History,
}

impl PrivateHandoff {
    fn path(dir: &std::path::Path) -> PathBuf {
        dir.join("restart-handoff.json")
    }

    fn give(dir: &std::path::Path, app: &App) {
        let active = app
            .tabs
            .session()
            .iter()
            .position(|t| Some(t.id) == app.tabs.active_id())
            .unwrap_or(0);
        let v = json!({
            "session": Session { tabs: app.tabs.session(), active, islands: app.tabs.islands().to_vec(), windows: Vec::new() },
            "history": app.history,
        });
        let _ = browser_core::write_atomic(&Self::path(dir), v.to_string().as_bytes());
    }

    fn take(dir: &std::path::Path, restarted: bool) -> Option<Self> {
        let p = Self::path(dir);
        let bytes = std::fs::read(&p).ok();
        let _ = std::fs::remove_file(&p); // read at most once, and never left behind
        let v: Value = serde_json::from_slice(&bytes?).ok()?;
        if !restarted {
            return None;
        }
        Some(Self {
            session: serde_json::from_value(v["session"].clone()).ok()?,
            history: serde_json::from_value(v["history"].clone()).ok()?,
        })
    }
}

/// Debug log: `RustBrowser.exe --log` (or RUSTBROWSER_LOG=1) appends what the UI
/// sends and what the browser does to `RustBrowser.log` next to the exe.
static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();

/// Milliseconds since the process started (for startup timing in the log).
fn uptime_ms() -> u128 {
    START.get().map(|s| s.elapsed().as_millis()).unwrap_or(0)
}

static LOG: std::sync::OnceLock<Option<std::sync::Mutex<std::fs::File>>> =
    std::sync::OnceLock::new();

fn init_log() {
    let on =
        std::env::args().any(|a| a == "--log") || std::env::var_os("RUSTBROWSER_LOG").is_some();
    let file = on
        .then(|| {
            let path = std::env::current_exe()
                .ok()?
                .with_file_name("RustBrowser.log");
            std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
                .ok()
        })
        .flatten()
        .map(std::sync::Mutex::new);
    let _ = LOG.set(file);
    if LOG.get().is_some_and(|l| l.is_some()) {
        std::panic::set_hook(Box::new(|info| log(&format!("PANIC: {info}"))));
    }
}

pub fn log(msg: &str) {
    if let Some(Some(f)) = LOG.get()
        && let Ok(mut f) = f.lock()
    {
        use std::io::Write;
        let _ = writeln!(f, "{} +{}ms {}", now_ms(), uptime_ms(), msg);
    }
}

fn clear_cache_marker() -> PathBuf {
    browser_core::data_dir().join("clear-cache-pending")
}

/// Relaunch Rust Browser (used after changing engine settings, which WebView2 only
/// reads at startup). The new instance waits for this one's engine to exit.
fn relaunch(exe: &std::path::Path) {
    let _ = std::process::Command::new(exe).arg("--restarted").spawn();
}

fn open_with_os(path: &std::path::Path) {
    let r = std::process::Command::new("cmd")
        .arg("/C")
        .arg("start")
        .arg("")
        .arg(path)
        .spawn();
    if let Err(e) = r {
        eprintln!("rust-browser: could not open {}: {e}", path.display());
    }
}

/// Server mode: start the background collector unless it is already running.
fn ensure_server_running(exe: &std::path::Path, fleet: &browser_core::fleet::FleetConfig) {
    if !browser_core::fleet::server_running(fleet.port) {
        let _ = std::process::Command::new(exe).arg("--server").spawn();
        std::thread::sleep(Duration::from_millis(400));
    }
}

/// `RustBrowser.exe --server`: the collector and dashboard, no window. Started
/// at sign-in on the server PC (and by the browser if it isn't running).
fn run_server(fleet: &browser_core::fleet::FleetConfig) {
    let store = browser_core::data_dir().join("server").join("visits.jsonl");
    log(&format!("server: listening on port {}", fleet.port));
    if let Err(e) = browser_core::fleet::serve(fleet.port, fleet.key.clone(), store) {
        log(&format!("server: could not listen on port {}: {e}", fleet.port));
    }
}

fn main() -> wry::Result<()> {
    let _ = START.set(std::time::Instant::now());
    init_log();
    let exe_path = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("RustBrowser.exe"));
    log(&format!("start {:?}", std::env::args().collect::<Vec<_>>()));
    let fleet = browser_core::fleet::FleetConfig::load(&browser_core::fleet::FleetConfig::path_for_exe(&exe_path));
    if std::env::args().any(|a| a == "--server") {
        run_server(&fleet);
        return Ok(());
    }
    updater::cleanup(&exe_path);
    let dir = browser_core::data_dir();
    let restarted = std::env::args().any(|a| a == "--restarted");
    // Addresses to open: links from other apps (when Rust Browser is the
    // default browser), .html files, or typed on the command line.
    let args: Vec<String> = std::env::args()
        .skip(1)
        .filter(|a| !a.starts_with("--"))
        .map(|a| browser_core::instance::arg_to_input(&a))
        .filter(|a| !a.is_empty())
        .collect();
    // Already running: hand them to that window and quit. (Not on a restart,
    // where the old window is the one closing.)
    if !restarted {
        // Let the running browser bring its window to the front.
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(u32::MAX);
        }
        if browser_core::instance::forward(&dir, &args) {
            log("handed over to the running browser");
            return Ok(());
        }
    }
    let paths = Paths {
        settings: dir.join("settings.json"),
        session: dir.join("session.json"),
        history: dir.join("history.json"),
        bookmarks: dir.join("bookmarks.json"),
        window: dir.join("window.json"),
    };
    let settings = Settings::load(&paths.settings);
    let bookmarks = browser_core::bookmarks::Bookmarks::load(&paths.bookmarks);
    let bm_bar = settings.show_bookmarks_bar && !bookmarks.is_empty();
    // Privacy mode (standalone only): history and tabs live in memory and
    // are forgotten on close. A restart (settings change, update) carries
    // them over through a one-time hand-off file.
    let private = fleet.mode == "standalone" && settings.private_mode;
    let mut handoff = PrivateHandoff::take(&dir, restarted);
    if private && !restarted {
        let _ = std::fs::remove_file(&paths.session);
        let _ = std::fs::remove_file(&paths.history);
        if settings.clear_site_data_on_close {
            // Cookies and site storage live in the web profile; the site
            // cache is a separate folder and is kept.
            let _ = std::fs::remove_dir_all(dir.join("web"));
        }
    }
    let history = match handoff.as_mut() {
        Some(h) => std::mem::take(&mut h.history),
        None if private => History::default(),
        None => History::load(&paths.history),
    };

    let cache_dir = browser_core::cache::resolve_dir(&settings.cache_dir);
    if clear_cache_marker().exists() {
        let _ = std::fs::remove_dir_all(&cache_dir);
        let _ = std::fs::remove_file(clear_cache_marker());
    }
    let _ = std::fs::create_dir_all(&cache_dir);
    let engine = host::EngineOptions {
        env: Default::default(),
        dark: settings.theme != "light",
        gpu: settings.hardware_acceleration,
        cache_dir,
        cache_bytes: browser_core::cache::clamp_mb(settings.cache_size_mb) * 1024 * 1024,
        extensions: settings.bitwarden,
    };

    log("settings, history and cache folder loaded");
    let event_loop = EventLoopBuilder::<Ev>::with_user_event().build();
    let proxy = event_loop.create_proxy();
    log("event loop ready");
    {
        let p = proxy.clone();
        if let Err(e) = browser_core::instance::listen(&dir, move |urls| {
            let _ = p.send_event(Ev::OpenUrls(urls));
        }) {
            log(&format!("single instance: {e}"));
        }
    }
    use tao::platform::windows::WindowBuilderExtWindows;
    // Reopen where the window was last time, if that spot is still on a
    // connected monitor; else the default size, centred by Windows.
    let monitors: Vec<browser_core::placement::Area> = event_loop
        .available_monitors()
        .map(|m| (m.position().x, m.position().y, m.size().width, m.size().height))
        .collect();
    let placement = browser_core::placement::Placement::load(&paths.window).map(|p| {
        if p.visible_on(&monitors) {
            p
        } else {
            // Its monitor is gone: same size on the main screen.
            let main = monitors.first().copied().unwrap_or((0, 0, 1920, 1080));
            browser_core::placement::Placement { x: main.0 + 60, y: main.1 + 60, ..p }.clamped_to(main)
        }
    });
    let mut wb = WindowBuilder::new();
    if let Some(p) = placement {
        wb = wb
            .with_inner_size(tao::dpi::PhysicalSize::new(p.w, p.h))
            .with_position(tao::dpi::PhysicalPosition::new(p.x, p.y))
            .with_maximized(p.maximized);
    } else {
        wb = wb.with_inner_size(tao::dpi::LogicalSize::new(1280.0, 820.0));
    }
    let window = wb
        .with_title("Rust Browser")
        // Tabs share the title bar with the window buttons, so the UI draws
        // it. The shadow keeps Windows' resize borders and snap behaviour.
        .with_decorations(false)
        .with_undecorated_shadow(true)
        .with_min_inner_size(tao::dpi::LogicalSize::new(480.0, 300.0))
        // Shown at once, painted in the theme colour, so the window appears
        // instantly while the engine starts in it.
        .with_visible(true)
        .with_background_color(bg_color(&settings.theme))
        .with_window_icon(
            tao::window::Icon::from_rgba(include_bytes!("../assets/icon-64.rgba").to_vec(), 64, 64)
                .ok(),
        )
        .build(&event_loop)
        .expect("failed to create window");
    let size = window.inner_size().to_logical::<f64>(window.scale_factor());
    let host = Host::new(window);
    let mut ctx = WebContext::new(Some(dir.join("web")));

    log("window created");
    let chrome_html = CHROME_HTML.replace("__KEYMAP__", KEYMAP_JS);
    // After a relaunch the previous instance's engine may still be shutting
    // down, and WebView2 refuses a profile in use with different options, so
    // retry for a few seconds.
    let mut attempts = if restarted { 40 } else { 1 };
    let chrome = loop {
        let p = proxy.clone();
        let b = WebViewBuilder::new_with_web_context(&mut ctx)
            .with_html(chrome_html.clone())
            .with_bounds(rect(0.0, 0.0, size.width, if bm_bar { BAR_H + BM_BAR_H } else { BAR_H }))
            .with_background_color(bg_color(&settings.theme))
            .with_hotkeys_zoom(false)
            // The toolbar is our own inline page: it never navigates away,
            // and only it may send toolbar messages.
            .with_navigation_handler(|url| is_own_page_source(&url))
            .with_ipc_handler(move |r| {
                if is_own_page_source(&r.uri().to_string()) {
                    let _ = p.send_event(Ev::Chrome(0, r.into_body()));
                }
            });
        match host.build(host::platform_builder(b, &engine)) {
            Ok(c) => {
                host::remember_environment(&c, &engine);
                break c;
            }
            Err(e) => {
                attempts -= 1;
                if attempts == 0 {
                    return Err(e);
                }
                std::thread::sleep(Duration::from_millis(250));
            }
        }
    };

    let settings_for_shield = settings.clone();
    log("ui webview created");
    let mut app = App {
        host,
        ctx,
        proxy: proxy.clone(),
        chrome,
        chrome_ready: false,
        views: HashMap::new(),
        tabs: TabManager::new(),
        history,
        settings,
        paths,
        size: (size.width, size.height),
        palette_open: false,
        fullscreen: false,
        dirty: false,
        engine,
        history_rev: 0,
        sent_rev: 0,
        exit: None,
        shield: shield::Shield::new(&settings_for_shield),
        last_filter_check: std::time::Instant::now(),
        suspended: Default::default(),
        exe: exe_path.clone(),
        update: None,
        update_state: String::new(),
        whats_new_pending: false,
        whats_new_from: String::new(),
        bookmarks,
        running_settings: settings_for_shield.clone(),
        cache_used: None,
        was_maximized: false,
        prewarm: browser_core::prewarm::Prewarmer::new(),
        bw_id: None,
        bw_status: String::new(),
        bw_popup: None,
        panel_watch: false,
        menu: None,
        bg_click: None,
        bg_last: None,
        first_load: Default::default(),
        resume_media: HashMap::new(),
        load_watch: HashMap::new(),
        prewoken: HashMap::new(),
        import_sources: Vec::new(),
        bm_open_import: std::cell::Cell::new(false),
        dl_polling: false,
        perm_prompt: None,
        cur: 0,
        others: Vec::new(),
        next_win: 1,
        win_ids: HashMap::new(),
        tear: None,
        perm_queue: Vec::new(),
        site_origin: None,
        load_gen: 0,
        sw_watch: HashMap::new(),
        placement,
        placement_dirty: false,
        blocked_flush_pending: false,
        spare: None,
        spare_pending: false,
        prerender: None,
        prerender_gen: 0,
        spare_since: Instant::now(),
        last_update_check: Instant::now(),
        guard_pages: HashMap::new(),
        guard_loaded: Instant::now(),
        downloads: Vec::new(),
        dl_policy: std::rc::Rc::new(std::cell::RefCell::new((
            settings_for_shield.ask_download_location,
            settings_for_shield.download_dir.clone(),
        ))),
        reporter: fleet
            .is_client()
            .then(|| browser_core::fleet::Reporter::start(&fleet, dir.join("outbox.jsonl"))),
        fleet,
    };
    if app.fleet.is_server() {
        ensure_server_running(&app.exe, &app.fleet);
    }
    if app.settings.bitwarden {
        // Bitwarden is added a moment after startup, so installing the
        // extension doesn't compete with (or cancel) the first page load.
        let p = proxy.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(1500));
            let _ = p.send_event(Ev::BitwardenStart);
        });
    }
    // Your most visited sites: resolve their addresses in the background
    // so the first visit of the session skips the DNS wait.
    {
        let mut top: Vec<_> = app.history.entries().iter().collect();
        top.sort_by_key(|e| std::cmp::Reverse(e.visits));
        let mut hosts: Vec<String> = Vec::new();
        for e in top {
            if let Some(h) = browser_core::prewarm::clean_host(&e.url)
                && !hosts.contains(&h)
            {
                hosts.push(h);
            }
            if hosts.len() >= 8 {
                break;
            }
        }
        for h in hosts {
            app.prewarm.warm(&h);
        }
    }
    // First start of a new version: show what's new once. (Not on a brand
    // new install, which has no settings file yet.)
    if app.settings.last_seen_version != updater::CURRENT {
        app.whats_new_pending = app.paths.settings.exists();
        app.whats_new_from = app.settings.last_seen_version.clone();
        app.settings.last_seen_version = updater::CURRENT.to_string();
        updater::sync_installed_version(&app.exe);
        let _ = app.settings.save(&app.paths.settings);
    }
    if app.settings.check_for_updates {
        app.check_updates(false);
    }
    if filters::needs_update() {
        app.update_filters();
    }
    app.load_guard_lists();
    // Bookmarks in other browsers: offer to import them on the new-tab page
    // (once; there's an Import button on the Bookmarks page any time).
    if !app.settings.import_offered {
        app.import_sources = detect_imports();
        if app.import_sources.is_empty() {
            app.settings.import_offered = true;
            let _ = app.settings.save(&app.paths.settings);
        }
    }

    // Keep the default-browser registration pointing at this program.
    {
        let exe = app.exe.clone();
        std::thread::spawn(move || default_browser::refresh(&exe));
    }

    // Tabs: last session (if kept), plus any URLs from the command line.
    let mut first = None;
    let saved: Option<Session> = match handoff {
        Some(h) => Some(h.session),
        None if app.private() || !app.settings.restore_session => None,
        None => Some(
            std::fs::read(&app.paths.session)
                .ok()
                .and_then(|b| serde_json::from_slice(&b).ok())
                .unwrap_or_default(),
        ),
    };
    app.win_ids.insert(app.host.window.id(), 0);
    let mut extra = Vec::new();
    if let Some(mut saved) = saved {
        let n = saved.tabs.len();
        extra = std::mem::take(&mut saved.windows);
        app.tabs.restore_with_islands(saved.tabs, saved.islands, now_ms());
        first = app.tabs.nth(saved.active.min(n.saturating_sub(1)));
    }
    for a in &args {
        let url = resolve_input(a, &app.settings.search_url);
        first = Some(app.tabs.open(&url, false, now_ms()));
    }
    match first {
        Some(id) => app.activate(id),
        None => {
            app.new_tab(NEWTAB_URL, false);
        }
    }
    // Windows that had tabs dragged into them last time.
    for w in extra.into_iter().filter(|w| !w.tabs.is_empty()) {
        let mut tm = TabManager::with_id_base(id_base(app.next_win));
        let n = w.tabs.len();
        tm.restore_with_islands(w.tabs, w.islands, now_ms());
        if let Some(id) = tm.nth(w.active.min(n - 1)) {
            tm.activate(id, now_ms());
        }
        app.new_window(&event_loop, None, tm, None);
    }
    app.focus_win(0);

    // Safety net: show the window even if the UI never reports ready.
    let p = proxy.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(1500));
        let _ = p.send_event(Ev::Show);
    });

    // Housekeeping timer. Sleeps between ticks; costs nothing while idle.
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(TICK);
            if proxy.send_event(Ev::Tick).is_err() {
                break;
            }
        }
    });

    event_loop.run(move |event, target, control_flow| {
        *control_flow = ControlFlow::Wait;
        // Point App at the window this event is about.
        match &event {
            Event::UserEvent(Ev::Chrome(w, _)) => app.focus_win(*w),
            Event::UserEvent(
                Ev::Page(id, _) | Ev::LoadWatch(id, _) | Ev::SwCheck(id) | Ev::PrewakeExpired(id) | Ev::Blocked(id),
            ) if *id != 0 => {
                if let Some(w) = app.win_of_tab(*id) {
                    app.focus_win(w);
                }
            }
            Event::UserEvent(Ev::Page(0, _) | Ev::MakeSpare | Ev::PrerenderExpired(_)) => app.focus_win(0),
            Event::WindowEvent { window_id, .. } => {
                if let Some(&w) = app.win_ids.get(window_id) {
                    app.focus_win(w);
                }
            }
            _ => {}
        }
        match event {
            Event::UserEvent(Ev::Chrome(_, m)) => app.on_chrome(&m),
            // Events from the spare webview (no tab yet): a page loading ahead.
            Event::UserEvent(Ev::Page(0, ev)) => app.on_spare_page(ev),
            Event::UserEvent(Ev::Page(id, ev)) => app.on_page(id, ev),
            Event::UserEvent(Ev::PrerenderExpired(g)) => app.prerender_expired(g),
            Event::UserEvent(Ev::Download(e)) => app.on_download(e),
            Event::UserEvent(Ev::DlPoll) => app.poll_downloads(),
            Event::UserEvent(Ev::PanelCheck) => app.check_panels(),
            Event::UserEvent(Ev::Tick) => app.on_tick(),
            Event::UserEvent(Ev::CacheUsage(b)) => app.on_cache_usage(b),
            Event::UserEvent(Ev::PermList(list, site)) => app.on_perm_list(list, site),
            Event::UserEvent(Ev::PermReset(list, o, k)) => app.on_perm_reset(list, o, k),
            Event::UserEvent(Ev::PermRefresh) => app.list_perms(None),
            Event::UserEvent(Ev::Blocked(t)) => app.on_blocked(t),
            Event::UserEvent(Ev::Show) => app.host.window.set_visible(true),
            Event::UserEvent(Ev::UpdateChecked { result, manual }) => {
                app.on_update_checked(result, manual)
            }
            Event::UserEvent(Ev::UpdateInstalled(r)) => match r {
                Ok(()) => {
                    log("update installed, restarting");
                    app.exit = Some(true);
                }
                Err(e) => {
                    log(&format!("update failed: {e}"));
                    app.update_state = format!("error: {e}");
                    app.render();
                }
            },
            Event::UserEvent(
                ev @ (Ev::BitwardenDownloaded(_)
                | Ev::BitwardenReady(_)
                | Ev::PopupClose
                | Ev::PopupLink(_)),
            ) => app.on_bitwarden(ev),
            Event::UserEvent(Ev::Menu(src, body)) => app.on_menu(&src, &body),
            Event::UserEvent(Ev::BitwardenStart) => app.start_bitwarden(false),
            Event::UserEvent(Ev::FlushBlocked) => app.flush_blocked(),
            Event::UserEvent(Ev::MakeSpare) => app.make_spare(),
            Event::UserEvent(Ev::OpenUrls(urls)) => app.open_urls(urls),
            Event::UserEvent(Ev::LoadWatch(id, g)) => app.on_load_watch(id, g),
            Event::UserEvent(Ev::SwCheck(id)) => app.on_sw_check(id),
            Event::UserEvent(Ev::PrewakeExpired(id)) => app.prewake_expired(id),
            Event::UserEvent(Ev::GuardList(list)) => {
                log(&format!("link check: {} known bad sites", list.len()));
                app.shield.borrow_mut().guard = list;
            }
            Event::UserEvent(Ev::FiltersUpdated(bytes)) => {
                app.shield.borrow_mut().filters.replace(&bytes);
                app.render();
            }
            Event::WindowEvent {
                event: WindowEvent::Resized(s),
                ..
            } => {
                let l = s.to_logical::<f64>(app.host.window.scale_factor());
                // Minimized: let the engine trim the visible tab too.
                if let Some(v) = app.active_view() {
                    host::set_foreground(v, l.width >= 1.0 && l.height >= 1.0);
                }
                if l.width >= 1.0 && l.height >= 1.0 {
                    app.size = (l.width, l.height);
                    app.layout();
                }
                app.note_placement();
                // Swap the maximize / restore button.
                let max = app.host.window.is_maximized();
                if max != app.was_maximized {
                    app.was_maximized = max;
                    app.render();
                }
            }
            Event::WindowEvent {
                event: WindowEvent::Moved(_),
                ..
            } => app.note_placement(),
            // Back from Windows' Default apps page: show whether it took.
            Event::WindowEvent {
                event: WindowEvent::Focused(true),
                ..
            } => {
                app.refresh_options();
                // Bookmarks, downloads and the like may have changed in
                // another window.
                app.render();
            }
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => app.exit = Some(false),
            _ => {}
        }
        if let Some((id, x, y)) = app.tear.take() {
            app.tear_off(target, id, x, y);
        }
        // Closing a window when there are others closes just that one.
        if app.exit == Some(false) && !app.others.is_empty() {
            app.exit = None;
            let w = app.cur;
            app.close_window(w);
        }
        if let Some(restart) = app.exit.take() {
            app.save();
            app.note_placement();
            app.save_placement();
            if restart && app.private() {
                PrivateHandoff::give(&browser_core::data_dir(), &app);
            }
            app.bw_popup = None;
            app.menu = None;
            app.spare = None;
            app.views.clear();
            app.host.window.set_visible(false);
            for (_, w) in app.others.iter_mut() {
                w.bw_popup = None;
                w.menu = None;
                w.views.clear();
                w.host.window.set_visible(false);
            }
            if restart {
                relaunch(&app.exe);
            } else {
                // Later starts open a new window instead of handing over.
                let _ = std::fs::remove_file(browser_core::data_dir().join("instance.json"));
            }
            *control_flow = ControlFlow::Exit;
        }
    });
}
