//! Cache and request-hook benchmark (run on Windows: `cargo run --release
//! --example cachebench`).
//!
//! A local server serves a page with 60 files over a simulated slow network
//! (40 ms per request, 6 at a time like a browser). Each setup loads the page
//! cold (empty cache), then again in a fresh webview with the same profile
//! (a revisit after restarting the browser), and reports the load time and
//! how many files the server had to send. Setups:
//!   plain      engine defaults
//!   cachedir   + Rust Browser's engine switches (--disk-cache-dir etc.)
//!   hook       + a request hook on every request, like ad blocking
//!   hook+hdr   + the hook also adds a header to every request

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use tao::event::{Event, StartCause};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tao::window::WindowBuilder;
use wry::{WebContext, WebView, WebViewBuilder, WebViewBuilderExtWindows};

const FILES: usize = 60;

#[derive(Debug)]
enum Ev {
    Loaded,
    Next,
}

struct Counters {
    full: AtomicUsize,
    not_modified: AtomicUsize,
}

fn serve(c: Arc<Counters>) -> u16 {
    serve_on(c, 0)
}

fn serve_on(c: Arc<Counters>, port: u16) -> u16 {
    let l = TcpListener::bind(("127.0.0.1", port)).unwrap();
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for s in l.incoming().flatten() {
            let c = c.clone();
            std::thread::spawn(move || {
                let mut s = s;
                let mut r = BufReader::new(s.try_clone().unwrap());
                loop {
                    let mut line = String::new();
                    if r.read_line(&mut line).unwrap_or(0) == 0 {
                        return;
                    }
                    let path = line.split_whitespace().nth(1).unwrap_or("/").to_string();
                    let mut inm = false;
                    loop {
                        let mut h = String::new();
                        if r.read_line(&mut h).unwrap_or(0) == 0 {
                            return;
                        }
                        if h.to_ascii_lowercase().starts_with("if-none-match") {
                            inm = true;
                        }
                        if h == "\r\n" {
                            break;
                        }
                    }
                    std::thread::sleep(Duration::from_millis(40));
                    let (ctype, body): (&str, Vec<u8>) = if path == "/" || path.starts_with("/?") {
                        let mut h = String::from("<!doctype html><title>bench</title>");
                        for i in 0..FILES {
                            if i.is_multiple_of(3) {
                                h.push_str(&format!("<script src=\"/s{i}.js\"></script>"));
                            } else {
                                h.push_str(&format!("<img src=\"/i{i}.svg\" width=8 height=8>"));
                            }
                        }
                        ("text/html", h.into_bytes())
                    } else if path.ends_with(".js") {
                        ("application/javascript", format!("var x{} = '{}';", path.len(), "a".repeat(20_000)).into_bytes())
                    } else {
                        ("image/svg+xml", format!("<svg xmlns='http://www.w3.org/2000/svg'><!--{}--></svg>", "b".repeat(20_000)).into_bytes())
                    };
                    // Half the files may be used for an hour without asking;
                    // the rest (and the page) are re-checked with ETag (304).
                    let fresh = path.contains('i') && !path.contains('?') && path.len().is_multiple_of(2);
                    let cc = if fresh { "max-age=3600" } else { "no-cache" };
                    let out = if inm && path != "/" {
                        c.not_modified.fetch_add(1, Ordering::Relaxed);
                        format!("HTTP/1.1 304 Not Modified\r\nETag: \"v1\"\r\nCache-Control: {cc}\r\nContent-Length: 0\r\n\r\n").into_bytes()
                    } else {
                        c.full.fetch_add(1, Ordering::Relaxed);
                        let mut o = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: {ctype}\r\nETag: \"v1\"\r\nCache-Control: {cc}\r\nContent-Length: {}\r\n\r\n",
                            body.len()
                        )
                        .into_bytes();
                        o.extend(body);
                        o
                    };
                    if s.write_all(&out).is_err() {
                        return;
                    }
                }
            });
        }
    });
    port
}

fn hook(wv: &WebView, header: bool) {
    use webview2_com::Microsoft::Web::WebView2::Win32::*;
    use webview2_com::{WebResourceRequestedEventHandler, take_pwstr};
    use windows::core::{HSTRING, PWSTR};
    use wry::WebViewExtWindows;
    let core = wv.webview();
    unsafe {
        core.AddWebResourceRequestedFilter(&HSTRING::from("*"), COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL)
            .unwrap();
        let (n, v) = (HSTRING::from("Sec-GPC"), HSTRING::from("1"));
        let mut tok = Default::default();
        core.add_WebResourceRequested(
            &WebResourceRequestedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let req = args.Request()?;
                let mut p = PWSTR::null();
                req.Uri(&mut p)?;
                let uri = take_pwstr(p);
                std::hint::black_box(uri.contains("doubleclick"));
                if header {
                    let _ = req.Headers().and_then(|h| h.SetHeader(&n, &v));
                }
                Ok(())
            })),
            &mut tok,
        )
        .unwrap();
    }
}

fn main() {
    let counters = Arc::new(Counters { full: AtomicUsize::new(0), not_modified: AtomicUsize::new(0) });
    let port = if std::env::args().nth(1).is_some() { 0 } else { serve(counters.clone()) };
    // With a folder argument the profiles are kept there, so a second run of
    // the benchmark measures a revisit after restarting the browser.
    let keep = std::env::args().nth(1).map(std::path::PathBuf::from);
    let base = keep
        .clone()
        .unwrap_or_else(|| std::env::temp_dir().join(format!("rb-cachebench-{}", std::process::id())));
    let restarted = base.join("plain").exists();
    let port: u16 = if keep.is_some() { 47613 } else { port };
    if keep.is_some() {
        // Same address on both runs, so the cache entries match.
        serve_on(counters.clone(), port);
    }
    let url = format!("http://127.0.0.1:{port}/");
    let event_loop = EventLoopBuilder::<Ev>::with_user_event().build();
    let proxy = event_loop.create_proxy();
    let window = WindowBuilder::new().with_title("cachebench").build(&event_loop).unwrap();

    let setups = ["plain", "cachedir", "hook", "hook+hdr"];
    // (setup, run) pairs: run 0 = cold, 1 = revisit in a fresh webview.
    let mut steps: Vec<(usize, usize)> = Vec::new();
    for s in 0..setups.len() {
        steps.push((s, 0));
        steps.push((s, 1));
    }
    let mut step = 0usize;
    let mut ctxs: Vec<Option<WebContext>> = (0..setups.len()).map(|_| None).collect();
    let mut view: Option<WebView> = None;
    let mut started = Instant::now();
    let mut before = (0, 0);
    let mut results: Vec<String> = Vec::new();

    event_loop.run(move |event, _, flow| {
        *flow = ControlFlow::Wait;
        let start_step = |step: usize,
                          ctxs: &mut Vec<Option<WebContext>>,
                          view: &mut Option<WebView>,
                          started: &mut Instant,
                          before: &mut (usize, usize)| {
            let (s, _) = steps[step];
            *view = None;
            let dir = base.join(setups[s]);
            let ctx = ctxs[s].get_or_insert_with(|| WebContext::new(Some(dir.join("web"))));
            let p = proxy.clone();
            let mut b = WebViewBuilder::new_with_web_context(ctx)
                .with_on_page_load_handler(move |e, _| {
                    if matches!(e, wry::PageLoadEvent::Finished) {
                        let _ = p.send_event(Ev::Loaded);
                    }
                });
            if s >= 1 {
                b = b.with_additional_browser_args(format!(
                    "--disable-features=msWebOOUI,msPdfOOUI --enable-features=BackForwardCache --enable-quic --disk-cache-dir={} --disk-cache-size={}",
                    dir.join("cache").display(),
                    1024u64 * 1024 * 1024
                ));
            }
            let t0 = Instant::now();
            let wv = b.build(&window).unwrap();
            println!("{:<9} creating a webview took {} ms", setups[s], t0.elapsed().as_millis());
            if s >= 2 {
                hook(&wv, s == 3);
            }
            *before = (counters.full.load(Ordering::Relaxed), counters.not_modified.load(Ordering::Relaxed));
            *started = Instant::now();
            wv.load_url(&url).unwrap();
            *view = Some(wv);
        };
        match event {
            Event::NewEvents(StartCause::Init) => {
                start_step(step, &mut ctxs, &mut view, &mut started, &mut before);
            }
            Event::UserEvent(Ev::Loaded) => {
                let ms = started.elapsed().as_millis();
                // Let late requests finish before counting.
                std::thread::sleep(Duration::from_millis(300));
                let full = counters.full.load(Ordering::Relaxed) - before.0;
                let nm = counters.not_modified.load(Ordering::Relaxed) - before.1;
                let (s, run) = steps[step];
                let line = format!(
                    "{:<9} {:<8} {:>6} ms   downloaded {:>2}   not-modified {:>2}   from cache without asking {:>2}",
                    setups[s],
                    match (run, restarted) {
                        (0, false) => "cold",
                        (0, true) => "restart",
                        _ => "revisit",
                    },
                    ms,
                    full,
                    nm,
                    (FILES + 1).saturating_sub(full + nm)
                );
                println!("{line}");
                results.push(line);
                let p = proxy.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(500));
                    let _ = p.send_event(Ev::Next);
                });
            }
            Event::UserEvent(Ev::Next) => {
                step += 1;
                if step >= steps.len() {
                    view = None;
                    if keep.is_none() {
                        let _ = std::fs::remove_dir_all(&base);
                    }
                    *flow = ControlFlow::Exit;
                    return;
                }
                start_step(step, &mut ctxs, &mut view, &mut started, &mut before);
            }
            _ => {}
        }
    });
}
