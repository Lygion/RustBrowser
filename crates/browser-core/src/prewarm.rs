//! Look up a site's address before it's needed. While you type in the
//! address bar, the predicted site is resolved in the background, so by the
//! time you press Enter the DNS answer is already cached by Windows and
//! your network's resolver. At startup the same is done for your most
//! visited sites. One small worker thread; each host at most once a minute.

use std::collections::HashMap;
use std::net::ToSocketAddrs;
use std::sync::mpsc::{Sender, channel};
use std::time::{Duration, Instant};

pub struct Prewarmer {
    tx: Sender<String>,
}

impl Default for Prewarmer {
    fn default() -> Self {
        Self::new()
    }
}

impl Prewarmer {
    pub fn new() -> Self {
        let (tx, rx) = channel::<String>();
        std::thread::spawn(move || {
            let mut seen: HashMap<String, Instant> = HashMap::new();
            for host in rx {
                if seen.get(&host).is_some_and(|t| t.elapsed() < Duration::from_secs(60)) {
                    continue;
                }
                seen.insert(host.clone(), Instant::now());
                if seen.len() > 500 {
                    seen.retain(|_, t| t.elapsed() < Duration::from_secs(60));
                }
                let _ = (host.as_str(), 443).to_socket_addrs();
            }
        });
        Prewarmer { tx }
    }

    /// Queue a host (or URL) for a background lookup. Ignored if it isn't a
    /// plausible public hostname.
    pub fn warm(&self, host_or_url: &str) {
        if let Some(h) = clean_host(host_or_url) {
            let _ = self.tx.send(h);
        }
    }
}

/// "https://www.Example.com/path" -> "www.example.com". None for anything
/// that isn't a dotted hostname (IP literals, localhost, junk).
pub fn clean_host(s: &str) -> Option<String> {
    let s = s.trim();
    let s = s.split_once("://").map(|(_, r)| r).unwrap_or(s);
    let host = s.split(['/', '?', '#']).next()?.rsplit('@').next()?;
    let host = host.split(':').next()?.trim_end_matches('.').to_ascii_lowercase();
    let ok = host.len() <= 253
        && host.contains('.')
        && host.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
        && !host.split('.').any(|l| l.is_empty() || l.len() > 63)
        && !host.bytes().all(|b| b.is_ascii_digit() || b == b'.');
    ok.then_some(host)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts() {
        assert_eq!(clean_host("github.com").as_deref(), Some("github.com"));
        assert_eq!(clean_host("https://www.Example.com:8080/a?b").as_deref(), Some("www.example.com"));
        assert_eq!(clean_host("user@site.test/x").as_deref(), Some("site.test"));
        assert_eq!(clean_host("localhost"), None);
        assert_eq!(clean_host("192.168.1.1"), None);
        assert_eq!(clean_host("bad host.com"), None);
        assert_eq!(clean_host("a..b"), None);
    }
}
