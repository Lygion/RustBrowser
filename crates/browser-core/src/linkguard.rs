//! Link safety: what a link really opens, and whether that looks dangerous.
//!
//! Checked when you point at a link, before you click it. Everything runs on
//! this computer: nothing about the links you hover is sent anywhere. Known
//! bad sites come from the free phishing and malware lists by malware-filter
//! (the same ones uBlock Origin offers), downloaded once a day.
//!
//! Besides the lists, a few signs of a disguised link are recognised:
//! - the link text shows one web address but the link goes to another;
//! - the address names a big brand (google, paypal…) but isn't that brand's
//!   site, like `google-calendar-invite.com`;
//! - `https://google.com@evil.example` style addresses, which open the part
//!   after the `@`;
//! - look-alike letters (punycode), bare IP addresses and link shorteners,
//!   which hide where you end up.

use serde::Serialize;

/// Sites from the phishing / malware lists: whole hosts, and single pages
/// (host + path) on otherwise normal sites. The lists have a quarter of a
/// million entries, so only a 64-bit fingerprint of each is kept (about
/// 2 MB in all, instead of over 15 MB of text).
#[derive(Default, Debug, Clone)]
pub struct Blocklist {
    hosts: Vec<u64>,
    urls: Vec<u64>,
}

/// FNV-1a: a fixed, fast fingerprint (the same on every run).
fn fp(s: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

impl Blocklist {
    /// Read uBlock Origin style lists (`||host^`, `||host/path`). Lines with
    /// wildcards, exceptions or element rules are skipped.
    pub fn parse(texts: &[&str]) -> Self {
        let mut b = Blocklist::default();
        for text in texts {
            for line in text.lines() {
                let l = line.trim();
                let Some(rule) = l.strip_prefix("||") else { continue };
                let rule = rule.split('$').next().unwrap_or("").trim_end_matches('^');
                if rule.is_empty() || rule.contains(['*', ' ', '#']) {
                    continue;
                }
                let rule = rule.to_ascii_lowercase();
                if rule.contains('/') {
                    b.urls.push(fp(rule.trim_end_matches('/')));
                } else {
                    b.hosts.push(fp(&rule));
                }
            }
        }
        b.hosts.sort_unstable();
        b.hosts.dedup();
        b.urls.sort_unstable();
        b.urls.dedup();
        b.hosts.shrink_to_fit();
        b.urls.shrink_to_fit();
        b
    }

    pub fn len(&self) -> usize {
        self.hosts.len() + self.urls.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn has_host(&self, h: &str) -> bool {
        self.hosts.binary_search(&fp(h)).is_ok()
    }

    /// Is this address on a list? (The host or any parent domain, or this
    /// exact page.)
    pub fn listed(&self, url: &str) -> bool {
        let Some(p) = Parts::of(url) else { return false };
        let mut h = p.host_port.as_str();
        if self.has_host(h) || self.has_host(&p.host) {
            return true;
        }
        while let Some((_, rest)) = h.split_once('.') {
            if !rest.contains('.') {
                break;
            }
            if self.has_host(rest) {
                return true;
            }
            h = rest;
        }
        if self.urls.is_empty() {
            return false;
        }
        let path = p.path.trim_end_matches('/');
        let with_query = format!("{}{}{}", p.host_port, path, p.query);
        let without = format!("{}{}", p.host_port, path);
        [with_query.as_str(), without.as_str()]
            .iter()
            .any(|k| self.urls.binary_search(&fp(k)).is_ok())
    }
}

/// The pieces of a web address that matter here.
#[derive(Debug)]
struct Parts {
    scheme: String,
    /// Everything before an `@` in the address part (usually empty).
    userinfo: String,
    host: String,
    host_port: String,
    path: String,
    query: String,
}

impl Parts {
    fn of(url: &str) -> Option<Parts> {
        let url = url.trim();
        let (scheme, rest) = url.split_once("://")?;
        let scheme = scheme.to_ascii_lowercase();
        if !matches!(scheme.as_str(), "http" | "https") {
            return None;
        }
        let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let (authority, tail) = rest.split_at(end);
        let (userinfo, host_port) = match authority.rsplit_once('@') {
            Some((u, h)) => (u.to_string(), h),
            None => (String::new(), authority),
        };
        let host_port = host_port.to_ascii_lowercase();
        let host = if host_port.starts_with('[') {
            host_port.split(']').next().unwrap_or("").to_string() + "]"
        } else {
            host_port.split(':').next().unwrap_or("").to_string()
        };
        let host = host.trim_end_matches('.').to_string();
        if host.is_empty() {
            return None;
        }
        let tail = tail.split('#').next().unwrap_or("");
        let (path, query) = match tail.split_once('?') {
            Some((p, q)) => (p.to_string(), format!("?{q}")),
            None => (tail.to_string(), String::new()),
        };
        Some(Parts { scheme, userinfo, host, host_port, path, query })
    }
}

/// The site part of a host: `mail.google.com` -> `google.com`,
/// `www.bank.co.za` -> `bank.co.za`.
pub fn site_of(host: &str) -> String {
    let h = host.trim_end_matches('.').to_ascii_lowercase();
    psl::domain_str(&h).map(str::to_string).unwrap_or(h)
}

fn query_param(query: &str, names: &[&str]) -> Option<String> {
    for pair in query.trim_start_matches('?').split('&') {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        if names.contains(&k) {
            return Some(percent_decode(v));
        }
    }
    None
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16)
        {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(if b[i] == b'+' { b' ' } else { b[i] });
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Mail and social sites wrap links in their own redirect address (Gmail,
/// Outlook Safe Links, Facebook…). Return the address it really opens.
pub fn unwrap_redirect(url: &str) -> String {
    let mut url = url.trim().to_string();
    for _ in 0..3 {
        let Some(p) = Parts::of(&url) else { break };
        let site = site_of(&p.host);
        let next = match (site.as_str(), p.path.as_str()) {
            ("google.com", "/url") => query_param(&p.query, &["q", "url"]),
            ("outlook.com", _) if p.host.ends_with("safelinks.protection.outlook.com") => {
                query_param(&p.query, &["url"])
            }
            ("facebook.com", "/l.php") | ("messenger.com", "/l.php") => query_param(&p.query, &["u"]),
            ("youtube.com", "/redirect") => query_param(&p.query, &["q"]),
            ("linkedin.com", "/safety/go") => query_param(&p.query, &["url"]),
            ("slack-redir.net", "/link") => query_param(&p.query, &["url"]),
            ("steamcommunity.com", "/linkfilter/") => query_param(&p.query, &["url", "u"]),
            _ => None,
        };
        match next {
            Some(n) if n.starts_with("http://") || n.starts_with("https://") => url = n,
            _ => break,
        }
    }
    url
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Safe,
    Caution,
    Danger,
}

#[derive(Debug, Clone, Serialize)]
pub struct Verdict {
    pub level: Level,
    /// Where the link really goes (after unwrapping mail redirects).
    pub url: String,
    pub host: String,
    /// The site part of the host, shown in bold.
    pub site: String,
    /// Why, in plain words. Empty when safe.
    pub reasons: Vec<String>,
}

/// Brands that phishing pretends to be, with the sites that really are them.
const BRANDS: &[(&str, &str, &[&str])] = &[
    ("google", "Google", &["google.com", "google.co.za", "google.co.uk", "googleusercontent.com", "youtube.com", "gmail.com", "goo.gl", "g.co", "withgoogle.com", "googleapis.com", "blogspot.com"]),
    ("gmail", "Gmail", &["google.com", "gmail.com"]),
    ("microsoft", "Microsoft", &["microsoft.com", "live.com", "office.com", "microsoftonline.com", "outlook.com", "sharepoint.com", "office365.com", "msn.com", "windows.com", "azure.com", "aka.ms", "bing.com", "skype.com", "xbox.com", "onedrive.com", "microsoft365.com", "cloud.microsoft"]),
    ("outlook", "Outlook", &["outlook.com", "live.com", "office.com", "microsoft.com", "office365.com", "cloud.microsoft"]),
    ("office365", "Office 365", &["office.com", "office365.com", "microsoft.com", "microsoftonline.com", "cloud.microsoft"]),
    ("onedrive", "OneDrive", &["onedrive.com", "live.com", "microsoft.com", "sharepoint.com", "1drv.ms"]),
    ("sharepoint", "SharePoint", &["sharepoint.com", "microsoft.com"]),
    ("paypal", "PayPal", &["paypal.com", "paypal.me", "paypalobjects.com"]),
    ("apple", "Apple", &["apple.com", "icloud.com", "apple.co", "itunes.com"]),
    ("icloud", "iCloud", &["icloud.com", "apple.com"]),
    ("amazon", "Amazon", &["amazon.com", "amazon.co.za", "amazon.co.uk", "amazon.de", "amazonaws.com", "amzn.to", "a.co", "aws.amazon.com", "primevideo.com"]),
    ("netflix", "Netflix", &["netflix.com"]),
    ("facebook", "Facebook", &["facebook.com", "fb.com", "fb.me", "messenger.com", "meta.com"]),
    ("instagram", "Instagram", &["instagram.com", "facebook.com"]),
    ("whatsapp", "WhatsApp", &["whatsapp.com", "whatsapp.net", "wa.me"]),
    ("dropbox", "Dropbox", &["dropbox.com", "db.tt"]),
    ("docusign", "DocuSign", &["docusign.com", "docusign.net"]),
    ("adobe", "Adobe", &["adobe.com", "adobesign.com", "acrobat.com"]),
    ("steam", "Steam", &["steampowered.com", "steamcommunity.com", "steamstatic.com"]),
    ("discord", "Discord", &["discord.com", "discord.gg", "discordapp.com", "discord.media"]),
    ("binance", "Binance", &["binance.com"]),
    ("coinbase", "Coinbase", &["coinbase.com"]),
    ("metamask", "MetaMask", &["metamask.io"]),
    ("linkedin", "LinkedIn", &["linkedin.com", "lnkd.in"]),
    ("dhl", "DHL", &["dhl.com", "dhl.co.za", "dhl.de"]),
    ("fedex", "FedEx", &["fedex.com"]),
    ("github", "GitHub", &["github.com", "github.io", "githubusercontent.com"]),
    ("bitwarden", "Bitwarden", &["bitwarden.com"]),
    ("fnb", "FNB", &["fnb.co.za"]),
    ("absa", "Absa", &["absa.co.za", "absa.africa"]),
    ("capitec", "Capitec", &["capitecbank.co.za"]),
    ("nedbank", "Nedbank", &["nedbank.co.za"]),
    ("standardbank", "Standard Bank", &["standardbank.co.za", "standardbank.com"]),
    ("sars", "SARS", &["sars.gov.za"]),
];

/// Short-link services: the real destination is hidden until you click.
const SHORTENERS: &[&str] = &[
    "bit.ly", "tinyurl.com", "t.co", "goo.su", "is.gd", "cutt.ly", "ow.ly", "buff.ly", "rebrand.ly",
    "shorturl.at", "tiny.cc", "rb.gy", "t.ly", "s.id", "v.gd", "shorturl.gg", "bl.ink", "short.io",
    "lnkd.in", "qrco.de", "urlz.fr", "clck.ru", "u.to", "linktr.ee",
];

/// Words that make a short link text look like an account or document
/// button ("Accept invitation", "Sign in to Google", "View document").
const ACTION_WORDS: &[&str] = &[
    "sign in", "signin", "log in", "login", "verify", "confirm", "invite", "invitation", "calendar",
    "account", "password", "invoice", "payment", "document", "accept", "unlock", "suspended",
    "security", "update", "reset", "voicemail", "shared", "secure", "wallet", "refund", "delivery",
];

/// Web addresses written in the link text ("www.paypal.com",
/// "https://accounts.google.com/...").
fn hosts_in_text(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for w in text.split(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '(' | ')' | '"' | '\'' | ',')) {
        let w = w.trim_end_matches(['.', ':', ';', '!', '?']);
        let w = w.split_once("://").map(|(_, r)| r).unwrap_or(w);
        let host = w.split(['/', '?', '#']).next().unwrap_or("").to_ascii_lowercase();
        let host = host.rsplit('@').next().unwrap_or("").split(':').next().unwrap_or("").to_string();
        let labels: Vec<&str> = host.split('.').collect();
        let tld = labels.last().copied().unwrap_or("");
        if labels.len() >= 2
            && labels.iter().all(|l| !l.is_empty() && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
            && tld.len() >= 2
            && tld.bytes().all(|b| b.is_ascii_alphabetic())
            && psl::suffix_str(&host).is_some_and(|s| s != host)
            && (w.contains('/') || host.starts_with("www.") || text.trim().eq_ignore_ascii_case(w) || labels.len() >= 3 || known_tld(tld))
        {
            out.push(host);
        }
    }
    out
}

fn known_tld(t: &str) -> bool {
    matches!(t, "com" | "net" | "org" | "za" | "io" | "co" | "uk" | "de" | "gov" | "edu" | "info" | "me" | "app" | "dev")
}

fn is_ip(host: &str) -> bool {
    host.starts_with('[') || (host.split('.').count() == 4 && host.split('.').all(|p| p.parse::<u8>().is_ok()))
}

/// Check a link: `href` is its address, `text` what it shows on the page.
pub fn analyze(href: &str, text: &str, list: &Blocklist) -> Option<Verdict> {
    let url = unwrap_redirect(href);
    let p = Parts::of(&url)?;
    let site = if is_ip(&p.host) { p.host.clone() } else { site_of(&p.host) };
    let mut level = Level::Safe;
    let mut reasons = Vec::new();
    let mut flag = |l: Level, why: String| {
        level = level.max(l);
        reasons.push(why);
    };

    if list.listed(&url) || (url != href && list.listed(href)) {
        flag(Level::Danger, "This site is on the list of known phishing and malware sites.".into());
    }
    if !p.userinfo.is_empty() && p.userinfo.contains('.') {
        flag(
            Level::Danger,
            format!("The address starts with \"{}\" to look trustworthy, but it opens {}.", p.userinfo, p.host),
        );
    }
    // The text shows a web address that isn't where the link goes.
    let text = text.trim();
    let shown: Vec<String> = hosts_in_text(text);
    if let Some(h) = shown.iter().find(|h| site_of(h) != site) {
        flag(Level::Danger, format!("The link text shows {h}, but it opens {}.", p.host));
    }
    // Brand names in a site that isn't the brand's.
    // The host's words: "paypal.com.secure-login.ru" -> paypal, com, secure, login, ru.
    let tokens: Vec<&str> = p.host.split(['.', '-']).collect();
    for (key, name, sites) in BRANDS {
        let real = sites.iter().any(|s| site == *s || site.ends_with(&format!(".{s}")) || p.host.ends_with(&format!(".{s}")));
        if real {
            continue;
        }
        // "google-calendar.com": a word of its own. "paypalsecure.com": joined
        // to another word (could be innocent, so only a caution; short names
        // only at the start, so "pineapple" isn't Apple).
        let exact = tokens.iter().any(|t| t == key);
        let joined = !exact
            && key.len() >= 5
            && tokens.iter().any(|t| t.len() > key.len() && (t.starts_with(key) || (key.len() >= 6 && t.ends_with(key))));
        let words: Vec<&str> = text.split_whitespace().collect();
        let tl = text.to_ascii_lowercase();
        let in_text = tl.split(|c: char| !c.is_ascii_alphanumeric()).any(|w| w == *key)
            || (key.len() > 6 && tl.replace(' ', "").contains(key));
        if exact {
            flag(Level::Danger, format!("The address uses the name {name}, but it isn't {name}'s website."));
            break;
        }
        if joined {
            flag(Level::Caution, format!("The address contains the name {name}, but it isn't {name}'s website."));
            break;
        }
        if in_text && words.len() <= 8 && ACTION_WORDS.iter().any(|w| tl.contains(w)) {
            flag(Level::Caution, format!("The link mentions {name}, but it opens {site}, which isn't {name}'s website."));
            break;
        }
    }
    if p.host.split('.').any(|l| l.starts_with("xn--")) {
        flag(Level::Caution, "The address uses look-alike letters from another alphabet.".into());
    }
    if is_ip(&p.host) {
        flag(Level::Caution, "The link goes to a bare number address instead of a named website.".into());
    }
    if SHORTENERS.contains(&p.host.as_str()) || SHORTENERS.contains(&site.as_str()) {
        flag(Level::Caution, "This is a short link: the website it ends up on is hidden until you open it.".into());
    }
    if p.scheme == "http" && level > Level::Safe {
        reasons.push("The connection isn't encrypted (http).".into());
    }
    Some(Verdict { level, url, host: p.host, site, reasons })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lvl(href: &str, text: &str) -> Level {
        analyze(href, text, &Blocklist::default()).unwrap().level
    }

    #[test]
    fn honest_links_are_safe() {
        assert_eq!(lvl("https://calendar.google.com/calendar/event?eid=x", "Google Calendar invitation"), Level::Safe);
        assert_eq!(lvl("https://www.paypal.com/signin", "Log in to PayPal"), Level::Safe);
        assert_eq!(lvl("https://en.wikipedia.org/wiki/Rust", "Rust"), Level::Safe);
        assert_eq!(lvl("https://www.theverge.com/google-news", "Google announced a new phone"), Level::Safe);
        assert_eq!(lvl("https://github.com/x", "github.com/x"), Level::Safe);
        assert_eq!(lvl("https://www.fnb.co.za/", "www.fnb.co.za"), Level::Safe);
        assert_eq!(lvl("https://accounts.google.com/", "Sign in with Google"), Level::Safe);
    }

    #[test]
    fn disguised_links_are_flagged() {
        // The email button says it's a Google Calendar invite.
        assert_eq!(lvl("https://calendar-invites.xyz/a", "Accept Google Calendar invitation"), Level::Caution);
        assert_eq!(lvl("https://google-calendar-invite.com/x", "Accept"), Level::Danger);
        let v = analyze("https://calendar.google-invites.com/accept?e=1", "Accept Google Calendar invitation", &Blocklist::default()).unwrap();
        assert_eq!((v.level, v.site.as_str(), v.reasons.len()), (Level::Danger, "google-invites.com", 1));
        assert_eq!(lvl("https://evil.example/login", "https://accounts.google.com/signin"), Level::Danger);
        assert_eq!(lvl("https://www.paypal.com@evil.example/", "PayPal"), Level::Danger);
        assert_eq!(lvl("https://paypal.com.secure-login.ru/", "Log in"), Level::Danger);
        assert_eq!(lvl("https://xn--pypal-4ve.com/", "PayPal"), Level::Caution);
        assert_eq!(lvl("https://paypalsecure.net/", "Hi"), Level::Caution);
        assert_eq!(lvl("https://pineapple.com/", "Fruit"), Level::Safe);
        assert_eq!(lvl("http://192.168.4.20/login", "Click here"), Level::Caution);
        assert_eq!(lvl("https://bit.ly/3abc", "Your parcel"), Level::Caution);
    }

    #[test]
    fn mail_redirects_are_unwrapped() {
        let g = "https://www.google.com/url?q=https%3A%2F%2Fevil.example%2Fx&sa=D";
        assert_eq!(unwrap_redirect(g), "https://evil.example/x");
        let o = "https://eur01.safelinks.protection.outlook.com/?url=https%3A%2F%2Fgoogle-login.example%2F&data=1";
        let v = analyze(o, "Open document", &Blocklist::default()).unwrap();
        assert_eq!(v.host, "google-login.example");
        assert_eq!(v.level, Level::Danger);
    }

    #[test]
    fn blocklist() {
        let l = Blocklist::parse(&[
            "! Title: Phishing\n||bad-site.example^$all\n||docs.example.com/phish/page$all\n||1.2.3.4:8080^\n",
        ]);
        assert_eq!(l.len(), 3);
        assert!(l.listed("https://bad-site.example/anything"));
        assert!(l.listed("https://login.bad-site.example/"));
        assert!(l.listed("https://docs.example.com/phish/page"));
        assert!(l.listed("http://1.2.3.4:8080/x"));
        assert!(!l.listed("https://docs.example.com/other"));
        assert!(!l.listed("https://example.com/"));
        let v = analyze("https://bad-site.example/x", "Hello", &l).unwrap();
        assert_eq!(v.level, Level::Danger);
        assert_eq!(v.site, "bad-site.example");
    }
}
