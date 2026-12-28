//! What happens to the Bitwarden panel when the extension opens its own
//! window? (run on Windows: `extpopout <data folder> <extension folder> <mini|bitwarden> [guard]`)
//!
//! Rust Browser shows an extension's pop-out windows in a panel. This does
//! the same with a page and a panel, and prints every half second what is on
//! screen where the panel should be, plus each event the engine sends.
//! `mini` uses a tiny extension that creates, moves and closes its window
//! the way Bitwarden does; `bitwarden` clicks the real autofill menu.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use tao::event::{Event, StartCause};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy};
use tao::platform::windows::WindowExtWindows;
use tao::window::WindowBuilder;
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use windows::core::{HSTRING, Interface, PWSTR};
use wry::{NewWindowResponse, Rect, WebContext, WebView, WebViewBuilder, WebViewBuilderExtWindows, WebViewExtWindows};

#[path = "../src/panel.rs"]
mod panel_fix;

const PORT: u16 = 47615;
const PAGE: &str = r#"<!doctype html><title>login</title><body style="margin:0;background:#00ff00">
<form style="position:absolute;left:40px;top:40px"><input id="e" type="email" name="email" autocomplete="username" placeholder="Enter your E-Mail" style="width:380px;height:44px;box-sizing:border-box">
<br><input type="password" name="password" autocomplete="current-password" style="margin-top:200px;width:380px;height:44px"></form>"#;

#[link(name = "user32")]
unsafe extern "system" {
    fn GetDC(h: isize) -> isize;
    fn ReleaseDC(h: isize, dc: isize) -> i32;
    fn SetCursorPos(x: i32, y: i32) -> i32;
    fn mouse_event(flags: u32, dx: u32, dy: u32, data: u32, extra: usize);
}
#[link(name = "gdi32")]
unsafe extern "system" {
    fn GetPixel(dc: isize, x: i32, y: i32) -> u32;
}

fn pixel(x: i32, y: i32) -> String {
    unsafe {
        let dc = GetDC(0);
        let c = GetPixel(dc, x, y);
        ReleaseDC(0, dc);
        format!("#{:02x}{:02x}{:02x}", c & 255, (c >> 8) & 255, (c >> 16) & 255)
    }
}

fn click(x: i32, y: i32) {
    unsafe {
        SetCursorPos(x, y);
        std::thread::sleep(Duration::from_millis(150));
        mouse_event(2, 0, 0, 0, 0);
        std::thread::sleep(Duration::from_millis(60));
        mouse_event(4, 0, 0, 0, 0);
    }
}

#[derive(Debug)]
enum Ev {
    Log(String),
    Ready(String),
    NewWindow(String),
    Close,
    Click(i32, i32),
    Sample,
    Reload,
    Fallback(String),
    /// Look at the panel's place, like the app does.
    Guard,
    Gone,
    Quit,
}

fn serve(p: EventLoopProxy<Ev>) {
    let l = TcpListener::bind(("127.0.0.1", PORT)).unwrap();
    std::thread::spawn(move || {
        for s in l.incoming().flatten() {
            let p = p.clone();
            std::thread::spawn(move || {
                let mut s = s;
                let mut r = BufReader::new(s.try_clone().unwrap());
                let mut line = String::new();
                if r.read_line(&mut line).unwrap_or(0) == 0 {
                    return;
                }
                let mut len = 0usize;
                loop {
                    let mut h = String::new();
                    if r.read_line(&mut h).unwrap_or(0) == 0 || h == "\r\n" {
                        break;
                    }
                    if let Some(v) = h.to_ascii_lowercase().strip_prefix("content-length:") {
                        len = v.trim().parse().unwrap_or(0);
                    }
                }
                let mut body = vec![0; len];
                let _ = r.read_exact(&mut body);
                if line.contains("/log") {
                    let _ = p.send_event(Ev::Log(String::from_utf8_lossy(&body).to_string()));
                }
                let out = if line.contains("/log") { "" } else { PAGE };
                let _ = write!(
                    s,
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nAccess-Control-Allow-Origin: *\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{out}",
                    out.len()
                );
            });
        }
    });
}

fn register(wv: &WebView, dir: &std::path::Path, p: EventLoopProxy<Ev>) {
    use webview2_com::{ProfileAddBrowserExtensionCompletedHandler, take_pwstr};
    unsafe {
        let profile: ICoreWebView2Profile7 =
            wv.webview().cast::<ICoreWebView2_13>().unwrap().Profile().unwrap().cast().unwrap();
        let h = ProfileAddBrowserExtensionCompletedHandler::create(Box::new(move |r, ext| {
            match (r, ext) {
                (Ok(()), Some(e)) => {
                    let mut s = PWSTR::null();
                    e.Id(&mut s)?;
                    let _ = p.send_event(Ev::Ready(take_pwstr(s)));
                }
                (r, _) => {
                    let _ = p.send_event(Ev::Log(format!("extension failed: {r:?}")));
                }
            }
            Ok(())
        }));
        profile.AddBrowserExtension(&HSTRING::from(dir), &h).unwrap();
    }
}

fn later(p: &EventLoopProxy<Ev>, ms: u64, ev: Ev) {
    let p = p.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(ms));
        let _ = p.send_event(ev);
    });
}

fn rect(x: f64, y: f64, w: f64, h: f64) -> Rect {
    Rect { position: wry::dpi::LogicalPosition::new(x, y).into(), size: wry::dpi::LogicalSize::new(w, h).into() }
}

fn main() {
    let mut a = std::env::args().skip(1);
    let data = PathBuf::from(a.next().expect("data folder"));
    let ext = PathBuf::from(a.next().expect("extension folder"));
    let mini = a.next().as_deref() != Some("bitwarden");
    let guard = a.next().as_deref() == Some("guard.");
    let event_loop = EventLoopBuilder::<Ev>::with_user_event().build();
    let proxy = event_loop.create_proxy();
    serve(proxy.clone());
    let window = WindowBuilder::new()
        .with_title("extpopout")
        .with_decorations(false)
        .with_always_on_top(true)
        .with_position(tao::dpi::PhysicalPosition::new(0, 0))
        .with_inner_size(tao::dpi::LogicalSize::new(1000.0, 700.0))
        .build(&event_loop)
        .unwrap();
    let mut ctx = WebContext::new(Some(data));
    let p = proxy.clone();
    let page = WebViewBuilder::new_with_web_context(&mut ctx)
        .with_bounds(rect(0.0, 0.0, 1000.0, 700.0))
        .with_browser_extensions_enabled(true)
        .with_new_window_req_handler(move |url, _| {
            let _ = p.send_event(Ev::NewWindow(url));
            NewWindowResponse::Deny
        })
        .build_as_child(&window)
        .unwrap();
    register(&page, &ext, proxy.clone());
    let env = page.environment();
    let mut panel: Option<WebView> = None;
    let started = Instant::now();
    let mut last = String::new();
    event_loop.run(move |event, _, flow| {
        *flow = ControlFlow::Wait;
        let say = |m: String| {
            println!("+{:>6} ms  {m}", started.elapsed().as_millis());
            let _ = std::io::stdout().flush();
        };
        match event {
            Event::NewEvents(StartCause::Init) => {
                later(&proxy, 500, Ev::Sample);
                later(&proxy, if mini { 16_000 } else { 45_000 }, Ev::Quit);
            }
            Event::UserEvent(Ev::Log(m)) => say(format!("extension: {m}")),
            Event::UserEvent(Ev::Ready(id)) => {
                say(format!("extension ready: {id}"));
                let _ = page.load_url(&format!("http://127.0.0.1:{PORT}/"));
                if !mini {
                    // Load the page again once Bitwarden has started.
                    later(&proxy, 8_000, Ev::Reload);
                    // If its menu never showed, ask for its window directly.
                    let u = format!("chrome-extension://{id}/popup/index.html?uilocation=popout&singleActionPopout=auth_unlockExtension");
                    later(&proxy, 31_000, Ev::Fallback(u));
                    // Give Bitwarden time to start, then use its menu.
                    for (ms, x, y) in [(10_000, 200, 62), (13_000, 200, 110), (16_000, 600, 500), (17_000, 200, 62), (20_000, 200, 130), (23_000, 600, 500), (24_000, 200, 62), (27_000, 200, 160)] {
                        later(&proxy, ms, Ev::Click(x, y));
                    }
                }
            }
            Event::UserEvent(Ev::Click(x, y)) => {
                if panel.is_none() {
                    say(format!("click {x},{y}"));
                    std::thread::spawn(move || click(x, y));
                }
            }
            Event::UserEvent(Ev::NewWindow(url)) => {
                say(format!("new window asked for: {url} (panel already open: {})", panel.is_some()));
                if !url.starts_with("chrome-extension://") {
                    return;
                }
                panel = None;
                let p = proxy.clone();
                let v = WebViewBuilder::new()
                    .with_environment(env.clone())
                    .with_browser_extensions_enabled(true)
                    .with_bounds(rect(600.0, 60.0, 380.0, 600.0))
                    .with_url(&url)
                    .with_new_window_req_handler(move |u, _| {
                        let _ = p.send_event(Ev::NewWindow(u));
                        NewWindowResponse::Deny
                    })
                    .build_as_child(&window)
                    .unwrap();
                unsafe {
                    use webview2_com::{ProcessFailedEventHandler, WindowCloseRequestedEventHandler};
                    let mut t = Default::default();
                    let p = proxy.clone();
                    let _ = v.webview().add_WindowCloseRequested(
                        &WindowCloseRequestedEventHandler::create(Box::new(move |_, _| {
                            let _ = p.send_event(Ev::Close);
                            Ok(())
                        })),
                        &mut t,
                    );
                    let p = proxy.clone();
                    let _ = v.webview().add_ProcessFailed(
                        &ProcessFailedEventHandler::create(Box::new(move |_, a| {
                            let mut k = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
                            if let Some(a) = a {
                                a.ProcessFailedKind(&mut k)?;
                            }
                            let _ = p.send_event(Ev::Log(format!("PANEL PROCESS FAILED kind {}", k.0)));
                            Ok(())
                        })),
                        &mut t,
                    );
                }
                if guard {
                    let p = proxy.clone();
                    panel_fix::on_gone(&v, move || {
                        let _ = p.send_event(Ev::Gone);
                    });
                    later(&proxy, 200, Ev::Guard);
                }
                let _ = v.focus();
                panel = Some(v);
            }
            Event::UserEvent(Ev::Reload) => {
                let _ = page.reload();
            }
            Event::UserEvent(Ev::Fallback(u)) => {
                if panel.is_none() {
                    say("asking for the unlock window directly".into());
                    let _ = proxy.send_event(Ev::NewWindow(u));
                }
            }
            Event::UserEvent(Ev::Guard) => {
                if let Some(v) = &panel {
                    if panel_fix::keep_in_place(v) {
                        say("GUARD: panel had moved, put back".into());
                    }
                    later(&proxy, 200, Ev::Guard);
                }
            }
            Event::UserEvent(Ev::Gone) => {
                say("GUARD: panel is gone, closing it".into());
                panel = None;
            }
            Event::UserEvent(Ev::Close) => say("panel: WindowCloseRequested".into()),
            Event::UserEvent(Ev::Sample) => {
                let k = window.scale_factor();
                let at = |x: f64, y: f64| pixel((x * k) as i32, (y * k) as i32);
                let mut m = format!("screen: page {} menu {} {} panel {} {} {}", at(300.0, 600.0), at(200.0, 105.0), at(200.0, 135.0), at(790.0, 360.0), at(610.0, 70.0), at(970.0, 650.0));
                if let Some(v) = &panel {
                    unsafe {
                        let c = v.controller();
                        let mut vis = Default::default();
                        let mut b = Default::default();
                        let r1 = c.IsVisible(&mut vis);
                        let r2 = c.Bounds(&mut b);
                        m += &format!(" | controller visible {:?} {} bounds {:?} {},{},{},{}", r1.is_ok(), vis.as_bool(), r2.is_ok(), b.left, b.top, b.right, b.bottom);
                        let mut s = PWSTR::null();
                        m += &match v.webview().Source(&mut s) {
                            Ok(()) => format!(" at {}", webview2_com::take_pwstr(s)),
                            Err(e) => format!(" source error {e}"),
                        };
                    }
                    m += &children(window.hwnd());
                }
                if m != last {
                    say(m.clone());
                    last = m;
                }
                later(&proxy, 500, Ev::Sample);
            }
            Event::UserEvent(Ev::Quit) => *flow = ControlFlow::Exit,
            _ => {}
        }
    });
}

/// The window tree under `h`: class, visible, screen rectangle.
fn children(h: isize) -> String {
    use windows::Win32::Foundation::{HWND, LPARAM, RECT};
    use windows::Win32::UI::WindowsAndMessaging::{EnumChildWindows, GetClassNameW, GetWindowRect, IsWindowVisible};
    unsafe extern "system" fn each(h: HWND, l: LPARAM) -> windows::core::BOOL {
        unsafe {
            let out = &mut *(l.0 as *mut String);
            let mut n = [0u16; 64];
            let len = GetClassNameW(h, &mut n) as usize;
            let mut r = RECT::default();
            let _ = GetWindowRect(h, &mut r);
            *out += &format!("\n             {} vis {} {},{} {}x{}", String::from_utf16_lossy(&n[..len]), IsWindowVisible(h).as_bool(), r.left, r.top, r.right - r.left, r.bottom - r.top);
        }
        true.into()
    }
    let mut out = String::new();
    unsafe {
        let _ = EnumChildWindows(Some(HWND(h as *mut _)), Some(each), LPARAM(&mut out as *mut String as isize));
    }
    out
}
