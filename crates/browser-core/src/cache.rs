//! The on-disk site cache.
//!
//! Rust Browser hands this folder and size limit to the engine's own HTTP cache.
//! That cache stores every page, script, image and font it downloads, and on
//! a revisit asks the server only "has this changed?" (ETag /
//! If-Modified-Since). Unchanged files load straight from disk; only changed
//! ones are downloaded. Compiled JavaScript is cached alongside, so revisited
//! sites also skip re-compiling scripts. When the folder reaches its size
//! limit, the least recently used entries are evicted.

use std::path::{Path, PathBuf};

/// Smallest and largest cache sizes the UI allows, in MB.
pub const MIN_MB: u64 = 64;
pub const MAX_MB: u64 = 64 * 1024;

pub fn clamp_mb(mb: u64) -> u64 {
    mb.clamp(MIN_MB, MAX_MB)
}

/// Resolve the cache folder: the configured one, else `<exe folder>/cache`
/// when that is writable, else `<data dir>/cache`.
pub fn resolve_dir(configured: &str) -> PathBuf {
    if !configured.trim().is_empty() {
        return PathBuf::from(configured.trim());
    }
    if let Some(dir) = std::env::current_exe().ok().and_then(|e| e.parent().map(|p| p.join("cache")))
        && std::fs::create_dir_all(&dir).is_ok() && is_writable(&dir) {
            return dir;
        }
    crate::data_dir().join("cache")
}

fn is_writable(dir: &Path) -> bool {
    let probe = dir.join(".rustbrowser-write-test");
    let ok = std::fs::write(&probe, b"").is_ok();
    let _ = std::fs::remove_file(probe);
    ok
}

/// Total size of all files under `dir`, in bytes.
pub fn dir_size(dir: &Path) -> u64 {
    let mut total = 0;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            match e.metadata() {
                Ok(m) if m.is_dir() => stack.push(e.path()),
                Ok(m) => total += m.len(),
                Err(_) => {}
            }
        }
    }
    total
}

/// Parse what the user typed for a cache size: "512", "512mb", "2gb", "1.5 GB".
pub fn parse_size_mb(s: &str) -> Option<u64> {
    let s = s.trim().to_ascii_lowercase().replace(' ', "");
    let (num, mult) = if let Some(n) = s.strip_suffix("gb").or_else(|| s.strip_suffix('g')) {
        (n, 1024.0)
    } else if let Some(n) = s.strip_suffix("mb").or_else(|| s.strip_suffix('m')) {
        (n, 1.0)
    } else {
        (s.as_str(), 1.0)
    };
    let v: f64 = num.parse().ok()?;
    (v > 0.0).then(|| clamp_mb((v * mult).round() as u64))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_sizes() {
        assert_eq!(parse_size_mb("512"), Some(512));
        assert_eq!(parse_size_mb("2 GB"), Some(2048));
        assert_eq!(parse_size_mb("1.5gb"), Some(1536));
        assert_eq!(parse_size_mb("10"), Some(MIN_MB));
        assert_eq!(parse_size_mb("999gb"), Some(MAX_MB));
        assert_eq!(parse_size_mb("lots"), None);
        assert_eq!(parse_size_mb("0"), None);
    }

    #[test]
    fn measures_dirs() {
        let d = std::env::temp_dir().join(format!("rustbrowser-cache-test-{}", std::process::id()));
        std::fs::create_dir_all(d.join("sub")).unwrap();
        std::fs::write(d.join("a"), [0u8; 100]).unwrap();
        std::fs::write(d.join("sub/b"), [0u8; 50]).unwrap();
        assert_eq!(dir_size(&d), 150);
        std::fs::remove_dir_all(d).unwrap();
    }
}
