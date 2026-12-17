//! Managed setups: one **server** collects the browsing history of many
//! **client** browsers pointed at it and shows it on a dashboard.
//!
//! * Standalone (the default): nothing here runs.
//! * Client: every page the browser finishes loading is queued in an outbox
//!   file and sent to the server in small batches. If the server is down the
//!   outbox keeps it until it is back. The browser shows a "Managed" badge so
//!   the person using it can see that history is being reported.
//! * Server: `RustBrowser.exe --server` runs a small HTTP service (no window)
//!   that accepts reports from clients that know the access key, stores them
//!   in a JSONL file and serves the dashboard to this computer only.
//!
//! The mode is chosen in the installer, which writes `mode.json` next to the
//! exe. Plain std networking (HTTP/1.1, LAN use), no extra dependencies.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const DEFAULT_PORT: u16 = 8787;
const MAX_BODY: usize = 8 * 1024 * 1024;
const MAX_OUTBOX: usize = 50_000;
const MAX_IN_MEMORY: usize = 500_000;

// ------------------------------------------------------------------ config

/// `mode.json`, written by the installer next to `RustBrowser.exe`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FleetConfig {
    /// "standalone" (default), "client" or "server".
    pub mode: String,
    /// Client: the server's address, "host" or "host:port".
    pub server: String,
    /// Server: port to listen on (default 8787).
    pub port: u16,
    /// Shared access key. Clients must send it; the server checks it.
    pub key: String,
}

impl FleetConfig {
    pub fn load(path: &Path) -> Self {
        let mut c: FleetConfig = std::fs::read(path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        c.mode = c.mode.trim().to_ascii_lowercase();
        if !matches!(c.mode.as_str(), "client" | "server") {
            c.mode = "standalone".into();
        }
        if c.port == 0 {
            c.port = DEFAULT_PORT;
        }
        c.server = c.server.trim().to_string();
        c.key = c.key.trim().to_string();
        c
    }

    /// `mode.json` next to the running exe.
    pub fn path_for_exe(exe: &Path) -> PathBuf {
        exe.parent().unwrap_or(Path::new(".")).join("mode.json")
    }

    pub fn is_client(&self) -> bool {
        self.mode == "client" && !self.server.is_empty()
    }

    pub fn is_server(&self) -> bool {
        self.mode == "server"
    }

    /// Client: "host:port" to connect to (adds the default port).
    pub fn server_addr(&self) -> String {
        server_addr(&self.server)
    }

    /// Server: where the dashboard is, for this computer.
    pub fn dashboard_url(&self) -> String {
        format!("http://127.0.0.1:{}/", self.port)
    }
}

fn server_addr(s: &str) -> String {
    let s = s.trim().trim_start_matches("http://").trim_end_matches('/');
    let has_port = match s.rsplit_once(':') {
        Some((h, p)) => !h.is_empty() && !h.ends_with(':') && p.parse::<u16>().is_ok(),
        None => false,
    };
    if has_port { s.to_string() } else { format!("{s}:{DEFAULT_PORT}") }
}

// ------------------------------------------------------------------ visits

/// One page visit as reported by a client.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Visit {
    /// Client computer name.
    pub client: String,
    /// Windows user name on that computer.
    #[serde(default)]
    pub user: String,
    pub url: String,
    #[serde(default)]
    pub title: String,
    /// When the page loaded (ms since the Unix epoch, client clock).
    pub ms: u64,
}

/// This computer's name and user, for reports.
pub fn identity() -> (String, String) {
    let host = std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_else(|_| "unknown".into());
    let user = std::env::var("USERNAME").or_else(|_| std::env::var("USER")).unwrap_or_default();
    (host, user)
}

// ------------------------------------------------------------------ client

/// Queues visits and sends them to the server from a background thread.
pub struct Reporter {
    inner: Arc<ReporterInner>,
    client: String,
    user: String,
}

struct ReporterInner {
    addr: String,
    key: String,
    outbox_path: PathBuf,
    queue: Mutex<Vec<Visit>>,
    connected: AtomicBool,
    last_ok_ms: AtomicU64,
}

impl Reporter {
    /// Start reporting to `cfg.server`. Unsent visits from last time are
    /// picked up from `outbox_path`.
    pub fn start(cfg: &FleetConfig, outbox_path: PathBuf) -> Self {
        let queue: Vec<Visit> = std::fs::read_to_string(&outbox_path)
            .unwrap_or_default()
            .lines()
            .filter_map(|l| serde_json::from_str(l).ok())
            .collect();
        let inner = Arc::new(ReporterInner {
            addr: cfg.server_addr(),
            key: cfg.key.clone(),
            outbox_path,
            queue: Mutex::new(queue),
            connected: AtomicBool::new(false),
            last_ok_ms: AtomicU64::new(0),
        });
        let worker = inner.clone();
        std::thread::spawn(move || worker.run());
        let (client, user) = identity();
        Reporter { inner, client, user }
    }

    pub fn report(&self, url: &str, title: &str, ms: u64) {
        if !url.starts_with("http") {
            return;
        }
        let v = Visit {
            client: self.client.clone(),
            user: self.user.clone(),
            url: url.into(),
            title: title.into(),
            ms,
        };
        let line = serde_json::to_string(&v).unwrap_or_default();
        let mut q = self.inner.queue.lock().unwrap();
        if q.len() >= MAX_OUTBOX {
            q.remove(0);
        }
        q.push(v);
        // Persist right away so nothing is lost if the browser is closed
        // before the next send.
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&self.inner.outbox_path) {
            let _ = writeln!(f, "{line}");
        }
    }

    /// Server address, for the "Managed" badge.
    pub fn server(&self) -> &str {
        &self.inner.addr
    }

    /// Did the last contact with the server succeed?
    pub fn connected(&self) -> bool {
        self.inner.connected.load(Ordering::Relaxed)
    }

    /// Send everything queued now (blocking). Used by tests and on exit.
    pub fn flush(&self) -> bool {
        self.inner.send_pending(true)
    }
}

impl ReporterInner {
    fn run(&self) {
        let mut idle = 0u32;
        loop {
            std::thread::sleep(Duration::from_secs(3));
            idle += 1;
            // Send queued visits every 3 s; otherwise a heartbeat every
            // minute so the dashboard knows this client is online.
            let heartbeat = idle >= 20;
            if self.send_pending(heartbeat) {
                idle = 0;
            }
        }
    }

    /// Returns true if something was sent successfully.
    fn send_pending(&self, even_if_empty: bool) -> bool {
        let batch: Vec<Visit> = {
            let q = self.queue.lock().unwrap();
            q.iter().take(500).cloned().collect()
        };
        if batch.is_empty() && !even_if_empty {
            return false;
        }
        let body = serde_json::to_vec(&batch).unwrap_or_default();
        let (client, user) = identity();
        let ok = post(&self.addr, "/api/ingest", &self.key, &client, &user, &body);
        self.connected.store(ok, Ordering::Relaxed);
        if !ok {
            return false;
        }
        self.last_ok_ms.store(crate::now_ms(), Ordering::Relaxed);
        let mut q = self.queue.lock().unwrap();
        let n = batch.len().min(q.len());
        q.drain(..n);
        // Rewrite the outbox with whatever is still unsent.
        let rest: String = q.iter().filter_map(|v| serde_json::to_string(v).ok()).map(|l| l + "\n").collect();
        let _ = crate::write_atomic(&self.outbox_path, rest.as_bytes());
        true
    }
}

fn post(addr: &str, path: &str, key: &str, client: &str, user: &str, body: &[u8]) -> bool {
    let Some(sa) = addr.to_socket_addrs().ok().and_then(|mut a| a.next()) else { return false };
    let Ok(mut s) = TcpStream::connect_timeout(&sa, Duration::from_secs(3)) else { return false };
    let _ = s.set_read_timeout(Some(Duration::from_secs(10)));
    let _ = s.set_write_timeout(Some(Duration::from_secs(10)));
    let head = format!(
        "POST {path} HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\nX-RB-Key: {key}\r\nX-RB-Client: {}\r\nX-RB-User: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        header_safe(client),
        header_safe(user),
        body.len()
    );
    if s.write_all(head.as_bytes()).is_err() || s.write_all(body).is_err() {
        return false;
    }
    let mut status = String::new();
    BufReader::new(s).read_line(&mut status).is_ok() && status.split_whitespace().nth(1) == Some("200")
}

fn header_safe(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).collect()
}

// ------------------------------------------------------------------ server

/// Visits received so far, kept in memory and appended to a JSONL file.
pub struct Store {
    path: PathBuf,
    visits: Vec<Visit>,
    /// client -> (user, last contact ms), including heartbeats.
    seen: HashMap<String, (String, u64)>,
}

#[derive(Debug, Serialize, PartialEq)]
pub struct ClientSummary {
    pub client: String,
    pub user: String,
    pub visits: usize,
    pub last_visit_ms: u64,
    pub last_url: String,
    pub last_seen_ms: u64,
}

impl Store {
    pub fn open(path: PathBuf) -> Self {
        let mut visits: Vec<Visit> = std::fs::read_to_string(&path)
            .unwrap_or_default()
            .lines()
            .filter_map(|l| serde_json::from_str(l).ok())
            .collect();
        if visits.len() > MAX_IN_MEMORY {
            visits.drain(..visits.len() - MAX_IN_MEMORY);
        }
        Store { path, visits, seen: HashMap::new() }
    }

    pub fn add(&mut self, client: &str, user: &str, batch: Vec<Visit>, now: u64) {
        if !client.is_empty() {
            self.seen.insert(client.to_string(), (user.to_string(), now));
        }
        if batch.is_empty() {
            return;
        }
        if let Some(dir) = self.path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&self.path) {
            let text: String = batch.iter().filter_map(|v| serde_json::to_string(v).ok()).map(|l| l + "\n").collect();
            let _ = f.write_all(text.as_bytes());
        }
        self.visits.extend(batch);
        if self.visits.len() > MAX_IN_MEMORY {
            self.visits.drain(..self.visits.len() - MAX_IN_MEMORY);
        }
    }

    pub fn clients(&self) -> Vec<ClientSummary> {
        let mut map: HashMap<&str, ClientSummary> = HashMap::new();
        for v in &self.visits {
            let e = map.entry(&v.client).or_insert_with(|| ClientSummary {
                client: v.client.clone(),
                user: v.user.clone(),
                visits: 0,
                last_visit_ms: 0,
                last_url: String::new(),
                last_seen_ms: 0,
            });
            e.visits += 1;
            if v.ms >= e.last_visit_ms {
                e.last_visit_ms = v.ms;
                e.last_url = v.url.clone();
                e.user = v.user.clone();
            }
        }
        for (c, (user, ms)) in &self.seen {
            let e = map.entry(c).or_insert_with(|| ClientSummary {
                client: c.clone(),
                user: user.clone(),
                visits: 0,
                last_visit_ms: 0,
                last_url: String::new(),
                last_seen_ms: 0,
            });
            e.last_seen_ms = *ms;
        }
        let mut v: Vec<ClientSummary> = map.into_values().collect();
        v.sort_by_key(|c| c.client.to_lowercase());
        v
    }

    /// Newest first. `client` empty = all clients; `q` matches URL or title.
    pub fn history(&self, client: &str, q: &str, limit: usize) -> Vec<&Visit> {
        let q = q.to_lowercase();
        let mut hits: Vec<&Visit> = self
            .visits
            .iter()
            .filter(|v| client.is_empty() || v.client == client)
            .filter(|v| q.is_empty() || v.url.to_lowercase().contains(&q) || v.title.to_lowercase().contains(&q))
            .collect();
        // Batches from different clients arrive interleaved: order by visit time.
        hits.sort_by_key(|v| std::cmp::Reverse(v.ms));
        hits.truncate(limit);
        hits
    }
}

/// Run the collector and dashboard until the process ends. Fails if the
/// port is taken (for example another server is already running).
pub fn serve(port: u16, key: String, store_path: PathBuf) -> std::io::Result<()> {
    let listener = TcpListener::bind(("0.0.0.0", port))?;
    serve_on(listener, key, store_path);
    Ok(())
}

pub fn serve_on(listener: TcpListener, key: String, store_path: PathBuf) {
    let store = Arc::new(Mutex::new(Store::open(store_path)));
    let key = Arc::new(key);
    for conn in listener.incoming().flatten() {
        let (store, key) = (store.clone(), key.clone());
        std::thread::spawn(move || {
            let _ = handle(conn, &store, &key);
        });
    }
}

struct Request {
    method: String,
    path: String,
    query: HashMap<String, String>,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

fn read_request(s: &TcpStream) -> Option<Request> {
    let _ = s.set_read_timeout(Some(Duration::from_secs(15)));
    let mut r = BufReader::new(s);
    let mut line = String::new();
    r.read_line(&mut line).ok()?;
    let mut parts = line.split_whitespace();
    let method = parts.next()?.to_string();
    let target = parts.next()?.to_string();
    let mut headers = HashMap::new();
    loop {
        let mut h = String::new();
        if r.read_line(&mut h).ok()? == 0 {
            break;
        }
        let h = h.trim_end();
        if h.is_empty() {
            break;
        }
        if let Some((k, v)) = h.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
        if headers.len() > 100 {
            return None;
        }
    }
    let len: usize = headers.get("content-length").and_then(|v| v.parse().ok()).unwrap_or(0);
    if len > MAX_BODY {
        return None;
    }
    let mut body = vec![0; len];
    r.read_exact(&mut body).ok()?;
    let (path, qs) = target.split_once('?').unwrap_or((&target, ""));
    let query = qs
        .split('&')
        .filter_map(|kv| {
            let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
            (!k.is_empty()).then(|| (percent_decode(k), percent_decode(v)))
        })
        .collect();
    Some(Request { method, path: path.to_string(), query, headers, body })
}

pub fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < b.len() => {
                match u8::from_str_radix(std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or("x"), 16) {
                    Ok(v) => {
                        out.push(v);
                        i += 2;
                    }
                    Err(_) => out.push(b'%'),
                }
            }
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn respond(mut s: &TcpStream, code: u16, ctype: &str, body: &[u8]) -> std::io::Result<()> {
    let reason = match code {
        200 => "OK",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        _ => "Error",
    };
    let head = format!(
        "HTTP/1.1 {code} {reason}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n",
        body.len()
    );
    s.write_all(head.as_bytes())?;
    s.write_all(body)?;
    s.flush()
}

const DASHBOARD_HTML: &str = include_str!("dashboard.html");

fn handle(s: TcpStream, store: &Mutex<Store>, key: &str) -> std::io::Result<()> {
    let Some(req) = read_request(&s) else {
        return respond(&s, 400, "text/plain", b"bad request");
    };
    let local = s.peer_addr().map(|a| a.ip().is_loopback()).unwrap_or(false);
    let json = "application/json";
    match (req.method.as_str(), req.path.as_str()) {
        ("GET", "/api/ping") => respond(&s, 200, "text/plain", b"rust-browser-server"),
        ("POST", "/api/ingest") => {
            let given = req.headers.get("x-rb-key").map(String::as_str).unwrap_or("");
            if !key.is_empty() && !constant_eq(given, key) {
                return respond(&s, 403, "text/plain", b"wrong key");
            }
            let Ok(batch) = serde_json::from_slice::<Vec<Visit>>(&req.body) else {
                return respond(&s, 400, "text/plain", b"bad body");
            };
            let client = req.headers.get("x-rb-client").cloned().unwrap_or_default();
            let user = req.headers.get("x-rb-user").cloned().unwrap_or_default();
            store.lock().unwrap().add(&client, &user, batch, crate::now_ms());
            respond(&s, 200, "text/plain", b"ok")
        }
        // Everything below shows collected history: this computer only.
        _ if !local => respond(&s, 403, "text/plain", b"the dashboard is only available on the server computer"),
        ("GET", "/") => respond(&s, 200, "text/html; charset=utf-8", DASHBOARD_HTML.as_bytes()),
        ("GET", "/api/clients") => {
            let body = serde_json::to_vec(&json_clients(&store.lock().unwrap())).unwrap_or_default();
            respond(&s, 200, json, &body)
        }
        ("GET", "/api/history") => {
            let q = |k: &str| req.query.get(k).cloned().unwrap_or_default();
            let limit = q("limit").parse().unwrap_or(500).min(5000);
            let st = store.lock().unwrap();
            let body = serde_json::to_vec(&st.history(&q("client"), &q("q"), limit)).unwrap_or_default();
            respond(&s, 200, json, &body)
        }
        _ => respond(&s, 404, "text/plain", b"not found"),
    }
}

fn json_clients(st: &Store) -> serde_json::Value {
    serde_json::json!({ "now": crate::now_ms(), "clients": st.clients() })
}

fn constant_eq(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Is a Rust Browser server already answering on this port here?
pub fn server_running(port: u16) -> bool {
    let sa = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    let Ok(mut s) = TcpStream::connect_timeout(&sa, Duration::from_millis(300)) else { return false };
    let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
    if s.write_all(b"GET /api/ping HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n").is_err() {
        return false;
    }
    let mut text = String::new();
    let _ = s.read_to_string(&mut text);
    text.contains("rust-browser-server")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("rb-fleet-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn config_defaults_and_addresses() {
        let d = tmp("cfg");
        let p = d.join("mode.json");
        assert_eq!(FleetConfig::load(&p).mode, "standalone");
        std::fs::write(&p, r#"{"mode":"Client","server":" 192.168.1.20 ","key":"k"}"#).unwrap();
        let c = FleetConfig::load(&p);
        assert!(c.is_client());
        assert_eq!(c.server_addr(), "192.168.1.20:8787");
        assert_eq!(server_addr("10.0.0.5:9000"), "10.0.0.5:9000");
        assert_eq!(server_addr("http://pc-1/"), "pc-1:8787");
        std::fs::write(&p, r#"{"mode":"weird"}"#).unwrap();
        assert_eq!(FleetConfig::load(&p).mode, "standalone");
    }

    #[test]
    fn decode_query() {
        assert_eq!(percent_decode("a%20b+c%2Fd"), "a b c/d");
        assert_eq!(percent_decode("100%"), "100%");
        assert_eq!(percent_decode("%zz"), "%zz");
    }

    #[test]
    fn client_reports_reach_server_and_dashboard() {
        let d = tmp("e2e");
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let store_path = d.join("visits.jsonl");
        let sp = store_path.clone();
        std::thread::spawn(move || serve_on(listener, "secret".into(), sp));
        assert!(server_running(port));

        // Wrong key is refused and the visit stays in the outbox.
        let bad = FleetConfig { mode: "client".into(), server: format!("127.0.0.1:{port}"), port: 0, key: "nope".into() };
        let r = Reporter::start(&bad, d.join("outbox-bad.jsonl"));
        r.report("https://example.com/", "Example", 1);
        assert!(!r.flush());
        assert!(!r.connected());
        assert_eq!(std::fs::read_to_string(d.join("outbox-bad.jsonl")).unwrap().lines().count(), 1);

        // Right key: delivered, outbox emptied.
        let good = FleetConfig { key: "secret".into(), ..bad };
        let r = Reporter::start(&good, d.join("outbox.jsonl"));
        r.report("https://example.com/a", "A page", 10);
        r.report("https://news.test/b", "News", 20);
        r.report("rustbrowser://newtab", "", 30); // internal pages are not reported
        assert!(r.flush());
        assert!(r.connected());
        assert_eq!(std::fs::read_to_string(d.join("outbox.jsonl")).unwrap(), "");
        assert_eq!(std::fs::read_to_string(&store_path).unwrap().lines().count(), 2);

        // Dashboard API (we are on loopback).
        let get = |path: &str| {
            let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
            write!(s, "GET {path} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n").unwrap();
            let mut t = String::new();
            s.read_to_string(&mut t).unwrap();
            t
        };
        let clients = get("/api/clients");
        assert!(clients.contains("\"visits\":2"), "{clients}");
        let hist = get("/api/history?q=news");
        assert!(hist.contains("news.test") && !hist.contains("example.com"), "{hist}");
        assert!(get("/").contains("Rust Browser Server"));

        // Server restart keeps history.
        let st = Store::open(store_path);
        assert_eq!(st.history("", "", 10).len(), 2);
        assert_eq!(st.history("", "", 10)[0].url, "https://news.test/b");
    }
}
