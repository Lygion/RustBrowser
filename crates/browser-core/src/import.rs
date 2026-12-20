//! Import bookmarks from other browsers installed on this PC, or from a
//! bookmarks file exported by any browser (the common "HTML" format).
//!
//! - Chrome, Edge, Brave, Vivaldi, Opera and Opera GX keep bookmarks in a
//!   `Bookmarks` JSON file in each profile folder.
//! - Firefox keeps them in a database that is locked while it runs, but it
//!   also writes a daily backup (`bookmarkbackups/*.jsonlz4`): that is read.
//!
//! Folders are flattened (Rust Browser has a single list); the bookmarks
//! bar's items come first, in their order.

use serde_json::Value;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Chromium,
    Firefox,
    Html,
}

/// A place bookmarks can be imported from.
#[derive(Debug, Clone)]
pub struct Source {
    /// "Google Chrome", or "Google Chrome (Work)" when there are profiles.
    pub name: String,
    pub kind: Kind,
    pub path: PathBuf,
    /// How many bookmarks it has (web addresses only).
    pub count: usize,
}

/// Chromium-family browsers: (name, base folder, folder under it).
/// `local` is %LOCALAPPDATA%, `roaming` %APPDATA%.
fn chromium_dirs(local: &Path, roaming: &Path) -> Vec<(&'static str, PathBuf)> {
    vec![
        ("Google Chrome", local.join(r"Google\Chrome\User Data")),
        ("Microsoft Edge", local.join(r"Microsoft\Edge\User Data")),
        ("Brave", local.join(r"BraveSoftware\Brave-Browser\User Data")),
        ("Vivaldi", local.join(r"Vivaldi\User Data")),
        ("Opera GX", roaming.join(r"Opera Software\Opera GX Stable")),
        ("Opera", roaming.join(r"Opera Software\Opera Stable")),
    ]
}

/// Profile folder -> its display name, from the browser's "Local State".
fn profile_names(user_data: &Path) -> std::collections::HashMap<String, String> {
    let mut out = std::collections::HashMap::new();
    let Ok(b) = std::fs::read(user_data.join("Local State")) else { return out };
    let v: Value = serde_json::from_slice(&b).unwrap_or_default();
    if let Some(m) = v["profile"]["info_cache"].as_object() {
        for (dir, info) in m {
            if let Some(n) = info["name"].as_str() {
                out.insert(dir.clone(), n.to_string());
            }
        }
    }
    out
}

/// Find browsers with bookmarks on this PC.
pub fn detect(local: &Path, roaming: &Path) -> Vec<Source> {
    let mut found = Vec::new();
    for (name, base) in chromium_dirs(local, roaming) {
        if !base.is_dir() {
            continue;
        }
        let names = profile_names(&base);
        let mut files: Vec<(String, PathBuf)> = Vec::new();
        // Opera keeps the profile in the base folder itself.
        if base.join("Bookmarks").is_file() {
            files.push((String::new(), base.join("Bookmarks")));
        }
        if let Ok(rd) = std::fs::read_dir(&base) {
            let mut dirs: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.join("Bookmarks").is_file()).collect();
            dirs.sort();
            for d in dirs {
                let dir = d.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                files.push((names.get(&dir).cloned().unwrap_or(dir), d.join("Bookmarks")));
            }
        }
        let many = files.len() > 1;
        for (profile, path) in files {
            let count = read_chromium(&path).map(|b| b.len()).unwrap_or(0);
            if count == 0 {
                continue;
            }
            let name = if many && !profile.is_empty() { format!("{name} ({profile})") } else { name.to_string() };
            found.push(Source { name, kind: Kind::Chromium, path, count });
        }
    }
    // Firefox: each profile's newest bookmarks backup.
    let profiles = roaming.join(r"Mozilla\Firefox\Profiles");
    if let Ok(rd) = std::fs::read_dir(&profiles) {
        let mut list: Vec<(String, PathBuf)> = Vec::new();
        for e in rd.flatten() {
            if let Some(b) = newest_backup(&e.path()) {
                let dir = e.file_name().to_string_lossy().to_string();
                // "abcd1234.default-release" -> "default-release"
                let label = dir.split_once('.').map(|(_, r)| r.to_string()).unwrap_or(dir);
                list.push((label, b));
            }
        }
        list.sort();
        let many = list.len() > 1;
        for (label, path) in list {
            let count = read_firefox(&path).map(|b| b.len()).unwrap_or(0);
            if count > 0 {
                let name = if many { format!("Firefox ({label})") } else { "Firefox".into() };
                found.push(Source { name, kind: Kind::Firefox, path, count });
            }
        }
    }
    found
}

fn newest_backup(profile: &Path) -> Option<PathBuf> {
    let rd = std::fs::read_dir(profile.join("bookmarkbackups")).ok()?;
    rd.flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "jsonlz4"))
        .max_by_key(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok())
}

/// The bookmarks in a source: (address, title), web addresses only.
pub fn read(s: &Source) -> Result<Vec<(String, String)>, String> {
    match s.kind {
        Kind::Chromium => read_chromium(&s.path),
        Kind::Firefox => read_firefox(&s.path),
        Kind::Html => read_html_file(&s.path),
    }
}

fn web(url: &str) -> bool {
    url.starts_with("http://") || url.starts_with("https://")
}

pub fn read_chromium(path: &Path) -> Result<Vec<(String, String)>, String> {
    let b = std::fs::read(path).map_err(|e| e.to_string())?;
    parse_chromium(&b)
}

pub fn parse_chromium(json: &[u8]) -> Result<Vec<(String, String)>, String> {
    let v: Value = serde_json::from_slice(json).map_err(|e| e.to_string())?;
    fn walk(n: &Value, out: &mut Vec<(String, String)>) {
        if n["type"] == "url"
            && let Some(u) = n["url"].as_str().filter(|u| web(u))
        {
            out.push((u.to_string(), n["name"].as_str().unwrap_or("").to_string()));
        }
        for c in n["children"].as_array().into_iter().flatten() {
            walk(c, out);
        }
    }
    let mut out = Vec::new();
    for root in ["bookmark_bar", "other", "synced"] {
        walk(&v["roots"][root], &mut out);
    }
    Ok(out)
}

pub fn read_firefox(path: &Path) -> Result<Vec<(String, String)>, String> {
    let b = std::fs::read(path).map_err(|e| e.to_string())?;
    parse_firefox_backup(&b)
}

/// A Firefox `.jsonlz4` backup: "mozLz40\0", the size, then LZ4 data.
pub fn parse_firefox_backup(b: &[u8]) -> Result<Vec<(String, String)>, String> {
    if b.len() < 12 || &b[..8] != b"mozLz40\0" {
        return Err("not a Firefox bookmarks backup".into());
    }
    let size = u32::from_le_bytes([b[8], b[9], b[10], b[11]]) as usize;
    if size > 256 * 1024 * 1024 {
        return Err("backup too large".into());
    }
    let json = lz4_flex::block::decompress(&b[12..], size).map_err(|e| e.to_string())?;
    let v: Value = serde_json::from_slice(&json).map_err(|e| e.to_string())?;
    // Firefox roots: toolbar first, like the bookmarks bar.
    fn walk(n: &Value, out: &mut Vec<(String, String)>) {
        if let Some(u) = n["uri"].as_str().filter(|u| web(u)) {
            out.push((u.to_string(), n["title"].as_str().unwrap_or("").to_string()));
        }
        let mut kids: Vec<&Value> = n["children"].as_array().map(|a| a.iter().collect()).unwrap_or_default();
        kids.sort_by_key(|c| if c["root"] == "toolbarFolder" { 0 } else { 1 });
        for c in kids {
            walk(c, out);
        }
    }
    let mut out = Vec::new();
    walk(&v, &mut out);
    Ok(out)
}

pub fn read_html_file(path: &Path) -> Result<Vec<(String, String)>, String> {
    let b = std::fs::read(path).map_err(|e| e.to_string())?;
    Ok(parse_html(&String::from_utf8_lossy(&b)))
}

/// The bookmarks file every browser can export ("Netscape" HTML):
/// `<DT><A HREF="https://…" ADD_DATE="…">Title</A>`.
pub fn parse_html(html: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let lower = html.to_ascii_lowercase();
    let mut at = 0;
    while let Some(i) = lower[at..].find("<a ") {
        let start = at + i;
        let Some(tag_end) = lower[start..].find('>').map(|j| start + j) else { break };
        let tag = &html[start..tag_end];
        let href = attr(tag, "href");
        let close = lower[tag_end..].find("</a>").map(|j| tag_end + j).unwrap_or(tag_end + 1);
        let title = if close > tag_end { decode_entities(html[tag_end + 1..close].trim()) } else { String::new() };
        if let Some(h) = href.map(|h| decode_entities(&h)).filter(|h| web(h)) {
            out.push((h, title));
        }
        at = close.max(tag_end + 1);
    }
    out
}

fn attr(tag: &str, name: &str) -> Option<String> {
    let l = tag.to_ascii_lowercase();
    let i = l.find(&format!("{name}="))? + name.len() + 1;
    let rest = &tag[i..];
    let (q, rest) = match rest.chars().next()? {
        '"' => ('"', &rest[1..]),
        '\'' => ('\'', &rest[1..]),
        _ => (' ', rest),
    };
    Some(rest.split(q).next().unwrap_or("").to_string())
}

fn decode_entities(s: &str) -> String {
    s.replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&#039;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chromium() {
        let j = br#"{"roots":{"bookmark_bar":{"children":[
            {"type":"url","name":"GitHub","url":"https://github.com/"},
            {"type":"folder","name":"Dev","children":[{"type":"url","name":"Rust","url":"https://www.rust-lang.org/"}]},
            {"type":"url","name":"Bookmarklet","url":"javascript:alert(1)"}]},
            "other":{"children":[{"type":"url","name":"News","url":"https://news24.com/"}]},"synced":{"children":[]}}}"#;
        let b = parse_chromium(j).unwrap();
        assert_eq!(b.iter().map(|x| x.1.as_str()).collect::<Vec<_>>(), ["GitHub", "Rust", "News"]);
    }

    #[test]
    fn firefox_backup() {
        let json = br#"{"title":"","children":[
            {"root":"bookmarksMenuFolder","children":[{"title":"Mozilla","uri":"https://www.mozilla.org/"}]},
            {"root":"toolbarFolder","children":[{"title":"Wiki","uri":"https://wikipedia.org/"},{"title":"x","uri":"place:sort=8"}]}]}"#;
        let mut b = b"mozLz40\0".to_vec();
        b.extend((json.len() as u32).to_le_bytes());
        b.extend(lz4_flex::block::compress(json));
        let got = parse_firefox_backup(&b).unwrap();
        assert_eq!(got, vec![
            ("https://wikipedia.org/".to_string(), "Wiki".to_string()),
            ("https://www.mozilla.org/".to_string(), "Mozilla".to_string()),
        ]);
    }

    #[test]
    fn html_export() {
        let h = r#"<!DOCTYPE NETSCAPE-Bookmark-file-1><DL><p>
<DT><H3>Bar</H3><DL><p><DT><A HREF="https://github.com/" ADD_DATE="1">GitHub &amp; co</A>
<DT><a href='https://example.org/?a=1&amp;b=2'>Ex</a></DL><p>
<DT><A HREF="javascript:void(0)">js</A></DL>"#;
        assert_eq!(parse_html(h), vec![
            ("https://github.com/".to_string(), "GitHub & co".to_string()),
            ("https://example.org/?a=1&b=2".to_string(), "Ex".to_string()),
        ]);
    }

    #[test]
    fn detects_profiles() {
        let d = std::env::temp_dir().join(format!("rb-import-{}", std::process::id()));
        let (local, roaming) = (d.join("local"), d.join("roaming"));
        let ud = local.join(r"Google\Chrome\User Data");
        for p in ["Default", "Profile 1"] {
            std::fs::create_dir_all(ud.join(p)).unwrap();
            std::fs::write(ud.join(p).join("Bookmarks"), br#"{"roots":{"bookmark_bar":{"children":[{"type":"url","name":"a","url":"https://a.com/"}]}}}"#).unwrap();
        }
        std::fs::write(ud.join("Local State"), br#"{"profile":{"info_cache":{"Default":{"name":"Personal"},"Profile 1":{"name":"Work"}}}}"#).unwrap();
        let s = detect(&local, &roaming);
        let _ = std::fs::remove_dir_all(&d);
        assert_eq!(s.iter().map(|x| x.name.as_str()).collect::<Vec<_>>(), ["Google Chrome (Personal)", "Google Chrome (Work)"]);
        assert_eq!(s[0].count, 1);
    }
}
