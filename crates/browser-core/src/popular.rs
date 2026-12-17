//! Address-bar prediction: which site you most likely mean from a few letters.
//!
//! Candidates are your own most-visited sites first, then a built-in list of
//! popular sites in rough order of global traffic. The UI does the prefix
//! match locally on every keystroke, so prediction costs no round trip.

use crate::History;
use std::collections::HashMap;

/// Popular sites, most popular first.
pub const POPULAR: &[&str] = &[
    "google.com", "youtube.com", "facebook.com", "instagram.com", "wikipedia.org",
    "reddit.com", "x.com", "twitter.com", "whatsapp.com", "bing.com", "chatgpt.com",
    "claude.ai", "amazon.com", "yahoo.com", "tiktok.com", "linkedin.com", "netflix.com",
    "live.com", "outlook.com", "office.com", "microsoft.com", "twitch.tv", "discord.com",
    "github.com", "stackoverflow.com", "duckduckgo.com", "pinterest.com", "ebay.com",
    "spotify.com", "apple.com", "icloud.com", "zoom.us", "dropbox.com", "paypal.com",
    "imdb.com", "fandom.com", "quora.com", "weather.com", "cnn.com", "bbc.com",
    "bbc.co.uk", "nytimes.com", "theguardian.com", "espn.com", "aliexpress.com",
    "temu.com", "walmart.com", "etsy.com", "booking.com", "airbnb.com", "tripadvisor.com",
    "canva.com", "notion.so", "figma.com", "slack.com", "trello.com", "medium.com",
    "substack.com", "tumblr.com", "vimeo.com", "dailymotion.com", "soundcloud.com",
    "steampowered.com", "store.steampowered.com", "steamcommunity.com", "epicgames.com",
    "roblox.com", "minecraft.net", "ea.com", "ubisoft.com", "blizzard.com",
    "battle.net", "xbox.com", "playstation.com", "nintendo.com", "ign.com",
    "gamespot.com", "pcgamer.com", "polygon.com", "kotaku.com", "curseforge.com",
    "nexusmods.com", "gog.com", "itch.io", "humblebundle.com", "chess.com",
    "lichess.org", "op.gg", "u.gg", "mobalytics.gg", "tracker.gg", "hltv.org",
    "liquipedia.net", "speedrun.com", "kick.com", "patreon.com", "gmail.com",
    "mail.google.com", "drive.google.com", "docs.google.com", "maps.google.com",
    "translate.google.com", "news.google.com", "play.google.com", "gemini.google.com",
    "perplexity.ai", "huggingface.co", "openai.com", "anthropic.com", "gitlab.com",
    "npmjs.com", "crates.io", "docs.rs", "rust-lang.org", "python.org", "mozilla.org",
    "developer.mozilla.org", "w3schools.com", "archive.org", "craigslist.org",
    "zillow.com", "indeed.com", "glassdoor.com", "coursera.org", "udemy.com",
    "khanacademy.org", "duolingo.com", "nasa.gov", "who.int", "un.org", "forbes.com",
    "bloomberg.com", "reuters.com", "wsj.com", "washingtonpost.com", "foxnews.com",
    "nbcnews.com", "aljazeera.com", "news24.com", "takealot.com", "fnb.co.za",
    "capitecbank.co.za", "standardbank.co.za", "iol.co.za", "timeslive.co.za",
    "gumtree.co.za", "bol.com", "mercadolibre.com", "rakuten.co.jp", "naver.com",
    "baidu.com", "yandex.ru", "vk.com", "samsung.com", "nvidia.com", "amd.com",
    "intel.com", "logitech.com", "razer.com", "corsair.com", "steelseries.com",
    "speedtest.net", "virustotal.com", "cloudflare.com", "wordpress.com", "wix.com",
    "shopify.com", "stripe.com", "binance.com", "coinbase.com", "tradingview.com",
    "yelp.com", "uber.com", "doordash.com", "deliveroo.co.uk", "ikea.com", "nike.com",
    "adidas.com", "hm.com", "zara.com", "bestbuy.com", "target.com", "costco.com",
    "homedepot.com", "msn.com", "proton.me", "telegram.org", "web.whatsapp.com",
    "signal.org", "deepl.com", "grammarly.com", "goodreads.com", "letterboxd.com",
    "rottentomatoes.com", "genius.com", "bandcamp.com", "last.fm", "deezer.com",
    "music.youtube.com", "primevideo.com", "disneyplus.com", "hulu.com", "max.com",
    "crunchyroll.com", "showmax.com",
];

/// Host of a URL without scheme, `www.` or path: `https://www.a.com/x` → `a.com`.
pub fn host_of(url: &str) -> Option<&str> {
    let rest = url.split_once("://").map(|(_, r)| r)?;
    let host = rest.split(['/', '?', '#']).next()?;
    let host = host.rsplit_once('@').map(|(_, h)| h).unwrap_or(host);
    let host = host.strip_prefix("www.").unwrap_or(host);
    (!host.is_empty()).then_some(host)
}

/// Prediction candidates, best first: hosts you visit (by total visits),
/// then popular sites you haven't visited. Capped at `limit`.
pub fn candidates(history: &History, limit: usize) -> Vec<String> {
    let mut visits: HashMap<&str, u32> = HashMap::new();
    for e in history.entries() {
        if let Some(h) = host_of(&e.url)
            && !h.starts_with("localhost") && !h.starts_with("127.") {
                *visits.entry(h).or_default() += e.visits;
            }
    }
    let mut mine: Vec<(&str, u32)> = visits.into_iter().collect();
    mine.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    let mut out: Vec<String> = mine.iter().map(|(h, _)| h.to_string()).collect();
    for p in POPULAR {
        if !out.iter().any(|h| h == p) {
            out.push(p.to_string());
        }
    }
    out.truncate(limit);
    out
}

/// First candidate that starts with what was typed (ignoring scheme/`www.`).
pub fn predict<'a>(typed: &str, candidates: &'a [String]) -> Option<&'a str> {
    let t = typed.trim_start().to_ascii_lowercase();
    let t = t.split_once("://").map(|(_, r)| r).unwrap_or(&t);
    let t = t.strip_prefix("www.").unwrap_or(t);
    if t.is_empty() || t.contains(' ') {
        return None;
    }
    candidates.iter().map(String::as_str).find(|c| c.starts_with(t) && c.len() > t.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn popular_order_without_history() {
        let c = candidates(&History::default(), 1000);
        assert_eq!(predict("yo", &c), Some("youtube.com"));
        assert_eq!(predict("git", &c), Some("github.com"));
        assert_eq!(predict("https://www.red", &c), Some("reddit.com"));
        assert_eq!(predict("rust ", &c), None);
        assert_eq!(predict("youtube.com", &c), None);
    }

    #[test]
    fn your_history_beats_popularity() {
        let mut h = History::default();
        for _ in 0..3 {
            h.visit("https://www.yourgame.gg/leaderboard", 0);
        }
        let c = candidates(&h, 1000);
        assert_eq!(predict("yo", &c), Some("yourgame.gg"));
        assert_eq!(c[0], "yourgame.gg");
    }

    #[test]
    fn host_parsing() {
        assert_eq!(host_of("https://www.a.com/x?y"), Some("a.com"));
        assert_eq!(host_of("http://user@b.org:8080/"), Some("b.org:8080"));
        assert_eq!(host_of("rustbrowser://newtab"), Some("newtab"));
        assert_eq!(host_of("about:blank"), None);
    }
}
