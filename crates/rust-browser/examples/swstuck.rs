//! Reproduces the WebView2 "service worker stuck starting" bug and tests the
//! fix (run on Windows: `cargo run --release --example swstuck <folder>`).
//!
//! WebView2Feedback #5764: with any request filter installed (an ad
//! blocker's), a service worker that uses static routing (`addRoutes`, as
//! Gmail's does) can stay "starting" after the app restarts, so every request
//! it should answer hangs. The first run registers the worker; later runs
//! (with the same folder) time how long the page's picture takes, and if it
//! hangs, stop the stuck worker through the DevTools protocol like Rust
//! Browser now does, and time it again.

use std::cell::RefCell;
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::rc::Rc;
use std::time::{Duration, Instant};
use tao::event::{Event, StartCause};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tao::window::WindowBuilder;
use wry::{WebContext, WebViewBuilder, WebViewExtWindows};

const PAGE: &str = r#"<!doctype html><title>sw</title><body>
<script>
if (navigator.serviceWorker.controller) {
  const i = new Image(); i.onload = () => ipc.postMessage("img"); i.onerror = () => ipc.postMessage("imgerr");
  i.src = "/pic.svg?" + Date.now(); document.body.append(i);
} else {
  navigator.serviceWorker.register("/sw.js").then(() => navigator.serviceWorker.ready).then(() => setTimeout(() => ipc.postMessage("registered"), 1000));
}
</script>"#;

const SW: &str = r#"
self.addEventListener("install", (e) => {
  if (e.addRoutes) e.addRoutes([{ condition: { urlPattern: "/static*" }, source: "cache" }]);
  e.waitUntil(caches.open("v1").then((c) => c.addAll(["/static.css"])).then(() => self.skipWaiting()));
});
self.addEventListener("activate", (e) => e.waitUntil(self.clients.claim()));
self.addEventListener("fetch", (e) => e.respondWith(fetch(e.request)));
"#;

fn serve(port: u16) {
    let l = TcpListener::bind(("127.0.0.1", port)).unwrap();
    std::thread::spawn(move || {
        for s in l.incoming().flatten() {
            std::thread::spawn(move || {
                let mut s = s;
                let mut r = BufReader::new(s.try_clone().unwrap());
                loop {
                    let mut line = String::new();
                    if r.read_line(&mut line).unwrap_or(0) == 0 {
                        return;
                    }
                    let path = line.split_whitespace().nth(1).unwrap_or("/").to_string();
                    loop {
                        let mut h = String::new();
                        if r.read_line(&mut h).unwrap_or(0) == 0 || h == "\r\n" {
                            break;
                        }
                    }
                    let (ct, body) = if path.starts_with("/sw.js") {
                        ("application/javascript", SW.to_string())
                    } else if path.starts_with("/pic") {
                        ("image/svg+xml", "<svg xmlns='http://www.w3.org/2000/svg' width='4' height='4'/>".to_string())
                    } else if path.starts_with("/static") {
                        ("text/css", "body{}".to_string())
                    } else {
                        ("text/html", PAGE.to_string())
                    };
                    let out = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: {ct}\r\nCache-Control: no-cache\r\nContent-Length: {}\r\n\r\n{body}",
                        body.len()
                    );
                    if s.write_all(out.as_bytes()).is_err() {
                        return;
                    }
                }
            });
        }
    });
}

#[derive(Debug)]
enum Ev {
    Ipc(String),
    Watch,
    Check,
    GiveUp,
}

fn main() {
    let dir = std::path::PathBuf::from(std::env::args().nth(1).expect("folder"));
    serve(47614);
    let event_loop = EventLoopBuilder::<Ev>::with_user_event().build();
    let proxy = event_loop.create_proxy();
    let window = WindowBuilder::new().with_title("swstuck").build(&event_loop).unwrap();
    let mut ctx = WebContext::new(Some(dir.join("web")));
    let p = proxy.clone();
    let wv = WebViewBuilder::new_with_web_context(&mut ctx)
        .with_ipc_handler(move |r| {
            let _ = p.send_event(Ev::Ipc(r.into_body()));
        })
        .build(&window)
        .unwrap();
    // A request filter like the ad blocker's (lets everything through).
    unsafe {
        use webview2_com::Microsoft::Web::WebView2::Win32::*;
        use webview2_com::WebResourceRequestedEventHandler;
        use windows::core::{HSTRING, Interface};
        let core = wv.webview();
        let f = HSTRING::from("*");
        match core.cast::<ICoreWebView2_22>() {
            Ok(c) => c
                .AddWebResourceRequestedFilterWithRequestSourceKinds(
                    &f,
                    COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
                    COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL,
                )
                .unwrap(),
            Err(_) => core.AddWebResourceRequestedFilter(&f, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL).unwrap(),
        }
        let mut t = Default::default();
        core.add_WebResourceRequested(&WebResourceRequestedEventHandler::create(Box::new(|_, _| Ok(()))), &mut t)
            .unwrap();
    }
    let started = Instant::now();
    let states: Rc<RefCell<HashMap<String, String>>> = Default::default();
    let mut fixed = false;
    event_loop.run(move |event, _, flow| {
        *flow = ControlFlow::Wait;
        let done = |msg: String, flow: &mut ControlFlow| {
            println!("{msg}");
            *flow = ControlFlow::Exit;
        };
        match event {
            Event::NewEvents(StartCause::Init) => {
                wv.load_url("http://127.0.0.1:47614/").unwrap();
                let p = proxy.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_secs(8));
                    let _ = p.send_event(Ev::Watch);
                    std::thread::sleep(Duration::from_secs(20));
                    let _ = p.send_event(Ev::GiveUp);
                });
            }
            Event::UserEvent(Ev::Ipc(m)) => {
                let ms = started.elapsed().as_millis();
                match m.as_str() {
                    "registered" => done("first run: worker registered".into(), flow),
                    "img" => done(format!("picture loaded after {ms} ms{}", if fixed { " (after stopping the stuck worker)" } else { "" }), flow),
                    other => done(format!("{other} after {ms} ms"), flow),
                }
            }
            Event::UserEvent(Ev::Watch) => unsafe {
                use webview2_com::{CallDevToolsProtocolMethodCompletedHandler, DevToolsProtocolEventReceivedEventHandler, take_pwstr};
                use windows::core::{HSTRING, PWSTR};
                println!("STUCK: nothing after 8 s; asking for the worker states");
                let core = wv.webview();
                let recv = core.GetDevToolsProtocolEventReceiver(&HSTRING::from("ServiceWorker.workerVersionUpdated")).unwrap();
                let st = states.clone();
                let mut tok = 0i64;
                recv.add_DevToolsProtocolEventReceived(
                    &DevToolsProtocolEventReceivedEventHandler::create(Box::new(move |_, a| {
                        let Some(a) = a else { return Ok(()) };
                        let mut p = PWSTR::null();
                        a.ParameterObjectAsJson(&mut p)?;
                        let v: serde_json::Value = serde_json::from_str(&take_pwstr(p)).unwrap_or_default();
                        for ver in v["versions"].as_array().into_iter().flatten() {
                            if let (Some(id), Some(s)) = (ver["versionId"].as_str(), ver["runningStatus"].as_str()) {
                                st.borrow_mut().insert(id.into(), s.into());
                            }
                        }
                        Ok(())
                    })),
                    &mut tok,
                )
                .unwrap();
                core.CallDevToolsProtocolMethod(
                    &HSTRING::from("ServiceWorker.enable"),
                    &HSTRING::from("{}"),
                    &CallDevToolsProtocolMethodCompletedHandler::create(Box::new(|_, _| Ok(()))),
                )
                .unwrap();
                let p = proxy.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(1500));
                    let _ = p.send_event(Ev::Check);
                });
            },
            Event::UserEvent(Ev::Check) => unsafe {
                use webview2_com::CallDevToolsProtocolMethodCompletedHandler;
                use windows::core::HSTRING;
                println!("worker states: {:?}", states.borrow());
                let core = wv.webview();
                for (id, s) in states.borrow().iter() {
                    if s == "starting" {
                        fixed = true;
                        let _ = core.CallDevToolsProtocolMethod(
                            &HSTRING::from("ServiceWorker.stopWorker"),
                            &HSTRING::from(serde_json::json!({ "versionId": id }).to_string()),
                            &CallDevToolsProtocolMethodCompletedHandler::create(Box::new(|_, _| Ok(()))),
                        );
                    }
                }
            },
            Event::UserEvent(Ev::GiveUp) => done(format!("still nothing after {} ms (fix tried: {fixed})", started.elapsed().as_millis()), flow),
            _ => {}
        }
    });
}
