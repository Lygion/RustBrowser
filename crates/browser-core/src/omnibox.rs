//! Turns what the user typed in the address bar into a URL.

/// Resolve address-bar input into a loadable URL.
///
/// * Anything with a scheme (`https://`, `file://`, `about:`, `rustbrowser://`) is kept.
/// * Something that looks like a host (`example.com`, `localhost:3000`,
///   `192.168.1.1/admin`) gets `https://` (or `http://` for local hosts).
/// * Everything else becomes a search using `search_template`, where `{}` is
///   replaced by the percent-encoded query.
pub fn resolve_input(input: &str, search_template: &str) -> String {
    let s = input.trim();
    if s.is_empty() {
        return crate::NEWTAB_URL.to_string();
    }
    if has_scheme(s) {
        return s.to_string();
    }
    if !s.contains(char::is_whitespace) && looks_like_host(s) {
        let host = s.split(['/', '?', '#']).next().unwrap_or(s);
        let bare = host.split(':').next().unwrap_or(host);
        let local = bare == "localhost" || is_private_ipv4(bare);
        return format!("{}://{}", if local { "http" } else { "https" }, s);
    }
    search_template.replace("{}", &encode_query(s))
}

fn has_scheme(s: &str) -> bool {
    let lower = s.to_ascii_lowercase();
    if ["about:", "data:", "javascript:", "view-source:", "mailto:"]
        .iter()
        .any(|p| lower.starts_with(p))
    {
        return true;
    }
    match lower.find("://") {
        Some(i) if i > 0 => lower[..i]
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '+' || c == '-' || c == '.'),
        _ => false,
    }
}

fn looks_like_host(s: &str) -> bool {
    let host = s.split(['/', '?', '#']).next().unwrap_or(s);
    let (name, port) = match host.rsplit_once(':') {
        Some((n, p)) => (n, Some(p)),
        None => (host, None),
    };
    if let Some(p) = port
        && (p.is_empty() || !p.chars().all(|c| c.is_ascii_digit())) {
            return false;
        }
    if name.eq_ignore_ascii_case("localhost") {
        return true;
    }
    if name.parse::<std::net::Ipv4Addr>().is_ok() {
        return true;
    }
    let labels: Vec<&str> = name.split('.').collect();
    if labels.len() < 2 {
        return false;
    }
    let tld = labels[labels.len() - 1];
    tld.len() >= 2
        && tld.chars().all(|c| c.is_ascii_alphabetic())
        && labels.iter().all(|l| {
            !l.is_empty()
                && l.chars().all(|c| c.is_alphanumeric() || c == '-')
                && !l.starts_with('-')
                && !l.ends_with('-')
        })
}

fn is_private_ipv4(s: &str) -> bool {
    s.parse::<std::net::Ipv4Addr>()
        .map(|ip| ip.is_private() || ip.is_loopback())
        .unwrap_or(false)
}

fn encode_query(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 3);
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    const T: &str = "https://duckduckgo.com/?q={}";

    #[test]
    fn keeps_urls_with_scheme() {
        assert_eq!(resolve_input("https://a.io/x", T), "https://a.io/x");
        assert_eq!(resolve_input("file:///tmp/a.html", T), "file:///tmp/a.html");
        assert_eq!(resolve_input("about:blank", T), "about:blank");
    }

    #[test]
    fn adds_scheme_to_hosts() {
        assert_eq!(resolve_input("example.com", T), "https://example.com");
        assert_eq!(resolve_input("rust-lang.org/learn", T), "https://rust-lang.org/learn");
        assert_eq!(resolve_input("localhost:3000", T), "http://localhost:3000");
        assert_eq!(resolve_input("192.168.1.1/admin", T), "http://192.168.1.1/admin");
        assert_eq!(resolve_input("8.8.8.8", T), "https://8.8.8.8");
    }

    #[test]
    fn searches_everything_else() {
        assert_eq!(resolve_input("rust borrow checker", T), "https://duckduckgo.com/?q=rust+borrow+checker");
        assert_eq!(resolve_input("hello", T), "https://duckduckgo.com/?q=hello");
        assert_eq!(resolve_input("c++ & rust", T), "https://duckduckgo.com/?q=c%2B%2B+%26+rust");
        assert_eq!(resolve_input("file.txt is big", T), "https://duckduckgo.com/?q=file.txt+is+big");
        assert_eq!(resolve_input("v1.2", T), "https://duckduckgo.com/?q=v1.2");
    }

    #[test]
    fn empty_is_newtab() {
        assert_eq!(resolve_input("   ", T), crate::NEWTAB_URL);
    }
}
