//! Update checks against GitHub Releases (pure logic, no network).
//!
//! The app asks `api.github.com/repos/<repo>/releases/latest`. Only published
//! (non-draft, non-prerelease) releases are returned there, so nothing reaches
//! users until a release is published on purpose.

use serde::Deserialize;

/// Name of the Windows release asset the updater installs.
pub const WINDOWS_ASSET: &str = "RustBrowser.exe";

#[derive(Debug, Deserialize)]
struct Release {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    assets: Vec<Asset>,
}

#[derive(Debug, Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
    /// GitHub's own checksum of the uploaded file, "sha256:<hex>".
    #[serde(default)]
    digest: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Available {
    pub version: String,
    pub url: String,
    /// URL of a "<asset>.sha256" file, used if GitHub gave no digest.
    pub sha256_url: Option<String>,
    /// Expected SHA-256 (lowercase hex), if GitHub provided it.
    pub sha256: Option<String>,
    pub notes: String,
}

/// Parse "v1.2.3" / "1.2.3" into numbers. Pre-release suffixes are ignored.
pub fn parse_version(v: &str) -> Option<(u64, u64, u64)> {
    let v = v.trim().trim_start_matches(['v', 'V']);
    let core = v.split(['-', '+']).next()?;
    let mut it = core.split('.').map(|p| p.parse::<u64>());
    let major = it.next()?.ok()?;
    let minor = it.next().unwrap_or(Ok(0)).ok()?;
    let patch = it.next().unwrap_or(Ok(0)).ok()?;
    Some((major, minor, patch))
}

pub fn is_newer(candidate: &str, current: &str) -> bool {
    match (parse_version(candidate), parse_version(current)) {
        (Some(a), Some(b)) => a > b,
        _ => false,
    }
}

/// Given the JSON of `releases/latest`, return the update to install, if the
/// release is newer than `current` and carries the asset.
pub fn pick_update(release_json: &str, current: &str, asset: &str) -> Option<Available> {
    let r: Release = serde_json::from_str(release_json).ok()?;
    if r.draft || r.prerelease || !is_newer(&r.tag_name, current) {
        return None;
    }
    let a = r.assets.iter().find(|a| a.name.eq_ignore_ascii_case(asset))?;
    let sha_name = format!("{asset}.sha256");
    let sha256_url = r
        .assets
        .iter()
        .find(|a| a.name.eq_ignore_ascii_case(&sha_name))
        .map(|a| a.browser_download_url.clone());
    let sha256 = a
        .digest
        .as_deref()
        .and_then(|d| d.strip_prefix("sha256:"))
        .filter(|h| h.len() == 64 && h.chars().all(|c| c.is_ascii_hexdigit()))
        .map(str::to_ascii_lowercase);
    // Refuse an update we can't verify.
    if sha256.is_none() && sha256_url.is_none() {
        return None;
    }
    Some(Available {
        version: r.tag_name.trim_start_matches(['v', 'V']).to_string(),
        url: a.browser_download_url.clone(),
        sha256_url,
        sha256,
        notes: r.body.unwrap_or_default().chars().take(20_000).collect(),
    })
}

/// First 64-hex-digit token of a `.sha256` file ("<hex>  RustBrowser.exe").
pub fn parse_sha256_file(text: &str) -> Option<String> {
    let h = text.split_whitespace().next()?;
    (h.len() == 64 && h.chars().all(|c| c.is_ascii_hexdigit())).then(|| h.to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rel(tag: &str, extra: &str) -> String {
        format!(
            r#"{{"tag_name":"{tag}","draft":false,"prerelease":false,"body":"Faster tabs","assets":[
              {{"name":"RustBrowser.exe","browser_download_url":"https://github.com/o/r/releases/download/{tag}/RustBrowser.exe"{extra}}},
              {{"name":"RustBrowser.exe.sha256","browser_download_url":"https://github.com/o/r/releases/download/{tag}/RustBrowser.exe.sha256"}}]}}"#
        )
    }

    #[test]
    fn versions() {
        assert!(is_newer("v0.3.0", "0.2.0"));
        assert!(is_newer("1.0", "0.9.9"));
        assert!(!is_newer("v0.2.0", "0.2.0"));
        assert!(!is_newer("v0.1.9", "0.2.0"));
        assert!(!is_newer("garbage", "0.2.0"));
        assert_eq!(parse_version("v1.2.3-beta"), Some((1, 2, 3)));
    }

    #[test]
    fn picks_newer_release_with_digest() {
        let d = format!(r#","digest":"sha256:{}""#, "AB".repeat(32));
        let a = pick_update(&rel("v0.3.0", &d), "0.2.0", WINDOWS_ASSET).unwrap();
        assert_eq!(a.version, "0.3.0");
        assert_eq!(a.sha256.as_deref(), Some("ab".repeat(32).as_str()));
        assert!(a.url.ends_with("/RustBrowser.exe"));
    }

    #[test]
    fn ignores_same_or_older_and_drafts() {
        assert!(pick_update(&rel("v0.2.0", ""), "0.2.0", WINDOWS_ASSET).is_none());
        let draft = rel("v9.0.0", "").replace(r#""draft":false"#, r#""draft":true"#);
        assert!(pick_update(&draft, "0.2.0", WINDOWS_ASSET).is_none());
    }

    #[test]
    fn needs_a_checksum() {
        let a = pick_update(&rel("v0.3.0", ""), "0.2.0", WINDOWS_ASSET).unwrap();
        assert!(a.sha256.is_none() && a.sha256_url.is_some());
        let no_sha = r#"{"tag_name":"v0.3.0","assets":[{"name":"RustBrowser.exe","browser_download_url":"https://x/RustBrowser.exe"}]}"#;
        assert!(pick_update(no_sha, "0.2.0", WINDOWS_ASSET).is_none());
        assert_eq!(parse_sha256_file(&format!("{}  RustBrowser.exe\n", "C".repeat(64))), Some("c".repeat(64)));
    }
}
