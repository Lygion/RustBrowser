//! Rust Browser Shield: the built-in ad blocker and anti-tracker.
//!
//! * Network blocking: every request a page makes (scripts, images, frames,
//!   XHR, beacons, ...) is checked against EasyList + EasyPrivacy in Rust
//!   (~3 µs per request) before it leaves the machine. Blocked requests never
//!   hit the network, which is where most of the speed and memory win comes from.
//! * Cosmetic: per-site rules hide the empty boxes ads leave behind.
//! * Anti-tracking: the engine's own tracking prevention (blocks known
//!   trackers' cookies and storage), Global Privacy Control (`Sec-GPC: 1`
//!   and `navigator.globalPrivacyControl`), and tracking parameters
//!   (`utm_*`, `fbclid`, `gclid`, ...) stripped from links you open.
//! * Per-site off switch for sites that break, remembered in settings.

use crate::filters::Filters;
use browser_core::TabId;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

pub struct Shield {
    pub filters: Filters,
    pub block_ads: bool,
    pub anti_tracking: bool,
    pub off_sites: HashSet<String>,
    /// Main-frame URL of each tab (the "page" that third-party rules use).
    pub page_urls: HashMap<TabId, String>,
    /// Requests blocked on each tab's current page.
    pub blocked: HashMap<TabId, u32>,
    /// Link check: known phishing and malware sites.
    pub guard: browser_core::linkguard::Blocklist,
    pub guard_on: bool,
    /// Listed sites the user chose to open anyway (this session only).
    pub guard_allowed: HashSet<String>,
}

pub type SharedShield = Rc<RefCell<Shield>>;

impl Shield {
    pub fn new(s: &browser_core::Settings) -> SharedShield {
        Rc::new(RefCell::new(Shield {
            filters: Filters::load(),
            block_ads: s.block_ads,
            anti_tracking: s.anti_tracking,
            off_sites: s.blocking_off_sites.iter().cloned().collect(),
            page_urls: HashMap::new(),
            blocked: HashMap::new(),
            guard: Default::default(),
            guard_on: s.link_guard,
            guard_allowed: HashSet::new(),
        }))
    }

    /// Is blocking active for the page currently shown in this tab?
    pub fn active_for(&self, tab: TabId) -> bool {
        self.block_ads
            && self
                .page_urls
                .get(&tab)
                .and_then(|u| browser_core::privacy::site_key(u))
                .is_none_or(|k| !self.off_sites.contains(&k))
    }

    /// Record a main-frame navigation; returns a cleaned URL to load instead
    /// when the link carried tracking parameters.
    pub fn on_navigation(&mut self, tab: TabId, url: &str) -> Option<String> {
        if self.anti_tracking
            && let Some(clean) = browser_core::privacy::strip_tracking_params(url)
        {
            return Some(clean);
        }
        self.page_urls.insert(tab, url.to_string());
        self.blocked.insert(tab, 0);
        None
    }

    /// Should opening this address be stopped with a warning?
    pub fn guard_blocks(&self, url: &str) -> bool {
        self.guard_on
            && self.guard.listed(url)
            && !browser_core::prewarm::clean_host(url).is_some_and(|h| self.guard_allowed.contains(&h))
    }

    pub fn forget(&mut self, tab: TabId) {
        self.page_urls.remove(&tab);
        self.blocked.remove(&tab);
    }
}

/// Script injected into every page when anti-tracking is on.
pub const GPC_JS: &str = "try{Object.defineProperty(Navigator.prototype,'globalPrivacyControl',{get:()=>true,configurable:true})}catch(e){}";

/// JS that adds hide rules as a stylesheet (`slot` keeps site and generic
/// rules in separate, replaceable style elements).
pub fn cosmetic_js(css: &str, slot: &str) -> String {
    let css = serde_json::to_string(css).unwrap_or_default();
    format!(
        "(function(){{var id='__rustbrowser_{slot}';var s=document.getElementById(id);if(!s){{s=document.createElement('style');s.id=id;(document.head||document.documentElement).appendChild(s);}}s.textContent={css};}})()"
    )
}

/// JS that reports the page's class names and ids, so generic ad rules can
/// be matched against what is actually there. Runs after load and once more
/// a little later for late-inserted ad slots.
pub const COLLECT_JS: &str = "(function(){function go(){var c=new Set(),i=new Set();var all=document.querySelectorAll('[class],[id]');for(var k=0;k<all.length&&k<20000;k++){var e=all[k];if(e.id)i.add(e.id);var cl=e.classList;for(var j=0;j<cl.length;j++)c.add(cl[j]);}window.ipc.postMessage(JSON.stringify({t:'cosmetic',classes:[...c].slice(0,5000),ids:[...i].slice(0,5000)}));}go();setTimeout(go,2500);})()";

/// Hook a tab's webview: check every request against the filters.
pub fn install(
    wv: &wry::WebView,
    // Which tab the webview belongs to (set later for a spare webview).
    tab_slot: std::rc::Rc<std::cell::Cell<TabId>>,
    shield: SharedShield,
    on_blocked: impl Fn(TabId) + 'static,
    tracking_level: &str,
) {
    use webview2_com::Microsoft::Web::WebView2::Win32::*;
    use webview2_com::{WebResourceRequestedEventHandler, take_pwstr};
    use windows::core::{HSTRING, Interface, PWSTR};
    use wry::WebViewExtWindows;

    let core = wv.webview();
    let env = wv.environment();
    let anti_tracking = shield.borrow().anti_tracking;

    unsafe {
        // Engine-level tracking prevention for this profile.
        if let Ok(p) = core
            .cast::<ICoreWebView2_13>()
            .and_then(|c| c.Profile())
            .and_then(|p| p.cast::<ICoreWebView2Profile3>())
        {
            let level = match (anti_tracking, tracking_level) {
                (false, _) => COREWEBVIEW2_TRACKING_PREVENTION_LEVEL_NONE,
                (true, "basic") => COREWEBVIEW2_TRACKING_PREVENTION_LEVEL_BASIC,
                (true, "strict") => COREWEBVIEW2_TRACKING_PREVENTION_LEVEL_STRICT,
                _ => COREWEBVIEW2_TRACKING_PREVENTION_LEVEL_BALANCED,
            };
            let _ = p.SetPreferredTrackingPreventionLevel(level);
        }

        // Seeing every request costs time: the engine hands each one to
        // the browser and waits, and on a measured run that stalled some
        // page loads by up to 4 s. So the filter is on only where it's
        // needed, and is taken off on sites where blocking is off.
        fn set_filter(core: &ICoreWebView2, on: bool) -> windows::core::Result<()> {
            let filter = HSTRING::from("*");
            let (ctx, kinds) = (COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL, COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL);
            unsafe {
                match core.cast::<ICoreWebView2_22>() {
                    // Newer runtimes: also see requests from workers.
                    Ok(c) if on => c.AddWebResourceRequestedFilterWithRequestSourceKinds(&filter, ctx, kinds),
                    Ok(c) => c.RemoveWebResourceRequestedFilterWithRequestSourceKinds(&filter, ctx, kinds),
                    Err(_) if on => core.AddWebResourceRequestedFilter(&filter, ctx),
                    Err(_) => core.RemoveWebResourceRequestedFilter(&filter, ctx),
                }
            }
        }
        if set_filter(&core, true).is_err() {
            return;
        }
        let filtered = std::rc::Rc::new(std::cell::Cell::new(true));

        // Scriptlets (YouTube ad removal and the like) must run before the
        // page's own scripts. On every top-level navigation, register this
        // site's scriptlets to run when its document is created, replacing
        // the previous site's.
        {
            use std::cell::RefCell;
            use std::rc::Rc;
            use webview2_com::{AddScriptToExecuteOnDocumentCreatedCompletedHandler, NavigationStartingEventHandler};
            // (script id once registered, the script) of the current site.
            let current: Rc<RefCell<(Option<String>, String)>> = Default::default();
            let shield_nav = shield.clone();
            let core_nav = core.clone();
            let mut nav_token = Default::default();
            let _ = core.add_NavigationStarting(
                &NavigationStartingEventHandler::create(Box::new(move |_, args| {
                    let Some(args) = args else { return Ok(()) };
                    let mut p = PWSTR::null();
                    args.Uri(&mut p)?;
                    let uri = take_pwstr(p);
                    let js = {
                        let s = shield_nav.borrow();
                        let site_on = browser_core::privacy::site_key(&uri)
                            .is_none_or(|k| !s.off_sites.contains(&k));
                        // Filter only pages that need it.
                        let need = site_on && uri.starts_with("http") && (s.block_ads || s.anti_tracking);
                        if need != filtered.get() && set_filter(&core_nav, need).is_ok() {
                            filtered.set(need);
                        }
                        if s.block_ads && site_on && uri.starts_with("http") {
                            s.filters.scriptlet_js(&uri).unwrap_or_default()
                        } else {
                            String::new()
                        }
                    };
                    let mut cur = current.borrow_mut();
                    if cur.1 == js {
                        return Ok(()); // same site rules: already registered
                    }
                    if let Some(id) = cur.0.take() {
                        let _ = core_nav.RemoveScriptToExecuteOnDocumentCreated(&HSTRING::from(id));
                    }
                    cur.1 = js.clone();
                    if !js.is_empty() {
                        let slot = current.clone();
                        let core_rm = core_nav.clone();
                        let _ = core_nav.AddScriptToExecuteOnDocumentCreated(
                            &HSTRING::from(js.as_str()),
                            &AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(Box::new(
                                move |_, id| {
                                    let mut cur = slot.borrow_mut();
                                    if cur.1 == js {
                                        cur.0 = Some(id);
                                    } else {
                                        // The site changed again meanwhile.
                                        let _ = core_rm.RemoveScriptToExecuteOnDocumentCreated(&HSTRING::from(id));
                                    }
                                    Ok(())
                                },
                            )),
                        );
                    }
                    Ok(())
                })),
                &mut nav_token,
            );
        }

        let reason = HSTRING::from("Blocked by Rust Browser");
        let empty = HSTRING::new();
        let gpc_name = HSTRING::from("Sec-GPC");
        let gpc_val = HSTRING::from("1");
        let mut token = Default::default();
        let _ = core.add_WebResourceRequested(
            &WebResourceRequestedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let tab = tab_slot.get();
                let req = args.Request()?;
                let mut p = PWSTR::null();
                req.Uri(&mut p)?;
                let uri = take_pwstr(p);
                if !(uri.starts_with("http://")
                    || uri.starts_with("https://")
                    || uri.starts_with("ws"))
                {
                    return Ok(());
                }
                let mut ctx = COREWEBVIEW2_WEB_RESOURCE_CONTEXT::default();
                args.ResourceContext(&mut ctx)?;

                let block = {
                    let s = shield.borrow();
                    let page = s.page_urls.get(&tab).map(String::as_str).unwrap_or("");
                    if !s.active_for(tab) || page.is_empty() {
                        false
                    } else if ctx == COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT {
                        // Never block the page itself, only ad frames inside it.
                        uri != page && s.filters.should_block(&uri, page, "sub_frame")
                    } else {
                        s.filters.should_block(&uri, page, kind(ctx))
                    }
                };
                if block {
                    let resp = env.CreateWebResourceResponse(None, 403, &reason, &empty)?;
                    args.SetResponse(&resp)?;
                    *shield.borrow_mut().blocked.entry(tab).or_default() += 1;
                    on_blocked(tab);
                } else if anti_tracking {
                    let _ = req.Headers().and_then(|h| h.SetHeader(&gpc_name, &gpc_val));
                }
                Ok(())
            })),
            &mut token,
        );
    }

    fn kind(ctx: COREWEBVIEW2_WEB_RESOURCE_CONTEXT) -> &'static str {
        match ctx {
            COREWEBVIEW2_WEB_RESOURCE_CONTEXT_STYLESHEET => "stylesheet",
            COREWEBVIEW2_WEB_RESOURCE_CONTEXT_IMAGE => "image",
            COREWEBVIEW2_WEB_RESOURCE_CONTEXT_MEDIA
            | COREWEBVIEW2_WEB_RESOURCE_CONTEXT_TEXT_TRACK => "media",
            COREWEBVIEW2_WEB_RESOURCE_CONTEXT_FONT => "font",
            COREWEBVIEW2_WEB_RESOURCE_CONTEXT_SCRIPT => "script",
            COREWEBVIEW2_WEB_RESOURCE_CONTEXT_XML_HTTP_REQUEST
            | COREWEBVIEW2_WEB_RESOURCE_CONTEXT_FETCH
            | COREWEBVIEW2_WEB_RESOURCE_CONTEXT_EVENT_SOURCE => "xmlhttprequest",
            COREWEBVIEW2_WEB_RESOURCE_CONTEXT_WEBSOCKET => "websocket",
            COREWEBVIEW2_WEB_RESOURCE_CONTEXT_PING => "ping",
            COREWEBVIEW2_WEB_RESOURCE_CONTEXT_CSP_VIOLATION_REPORT => "csp_report",
            _ => "other",
        }
    }
}
