//! How much does the ad blocker's request filter slow page loads?
//! (run on Windows: `cargo run --release --example loadbench <folder> <hook|nohook> <url>`)
//!
//! Loads the page five times (first cold, then from cache) and prints when
//! the page finished loading, with or without a request filter that sees
//! every request (like Rust Browser's shield) but lets everything through.

use std::time::{Duration, Instant};
use tao::event::{Event, StartCause};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tao::window::WindowBuilder;
use wry::{WebContext, WebViewBuilder, WebViewExtWindows};

const REPORT: &str = r#"
addEventListener("load", () => setTimeout(() => {
  const n = performance.getEntriesByType("navigation")[0];
  const r = performance.getEntriesByType("resource");
  const last = r.reduce((a, e) => Math.max(a, e.responseEnd), 0);
  window.ipc.postMessage(JSON.stringify({ load: Math.round(n.loadEventEnd), lastResource: Math.round(last), resources: r.length }));
}, 3000));
"#;

#[derive(Debug)]
enum Ev {
    Ipc(String),
    Next,
}

fn main() {
    let mut a = std::env::args().skip(1);
    let dir = std::path::PathBuf::from(a.next().expect("folder"));
    let hook = a.next().as_deref() == Some("hook");
    let url = a.next().expect("url");
    let event_loop = EventLoopBuilder::<Ev>::with_user_event().build();
    let proxy = event_loop.create_proxy();
    let window = WindowBuilder::new().with_title("loadbench").build(&event_loop).unwrap();
    let mut ctx = WebContext::new(Some(dir));
    let p = proxy.clone();
    let wv = WebViewBuilder::new_with_web_context(&mut ctx)
        .with_initialization_script(REPORT)
        .with_ipc_handler(move |r| {
            let _ = p.send_event(Ev::Ipc(r.into_body()));
        })
        .build(&window)
        .unwrap();
    if hook {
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
            core.add_WebResourceRequested(
                &WebResourceRequestedEventHandler::create(Box::new(|_, args| {
                    // Read the address, like the real filter does.
                    if let Some(a) = args {
                        let r = a.Request()?;
                        let mut p = windows::core::PWSTR::null();
                        r.Uri(&mut p)?;
                        let _ = webview2_com::take_pwstr(p);
                    }
                    Ok(())
                })),
                &mut t,
            )
            .unwrap();
        }
    }
    let mut run = 0;
    let mut started = Instant::now();
    event_loop.run(move |event, _, flow| {
        *flow = ControlFlow::Wait;
        match event {
            Event::NewEvents(StartCause::Init) | Event::UserEvent(Ev::Next) => {
                if run == 5 {
                    *flow = ControlFlow::Exit;
                    return;
                }
                run += 1;
                started = Instant::now();
                wv.load_url(&url).unwrap();
            }
            Event::UserEvent(Ev::Ipc(m)) => {
                println!("{} run {run}: {m} (wall {} ms)", if hook { "hook" } else { "nohook" }, started.elapsed().as_millis() - 3000);
                let p = proxy.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(500));
                    let _ = p.send_event(Ev::Next);
                });
            }
            _ => {}
        }
    });
}
