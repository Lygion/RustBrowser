//! Reading CHANGELOG.md: one `## <version> ...` section per release.

/// The section for `version` (without its `## ` heading line), trimmed.
pub fn section(md: &str, version: &str) -> Option<String> {
    let v = version.trim().trim_start_matches(['v', 'V']);
    let mut out = Vec::new();
    let mut inside = false;
    for line in md.lines() {
        if let Some(h) = line.strip_prefix("## ") {
            if inside {
                break;
            }
            let first = h.split_whitespace().next().unwrap_or("").trim_start_matches(['v', 'V']);
            inside = first == v;
            continue;
        }
        if inside {
            out.push(line);
        }
    }
    let text = out.join("\n").trim().to_string();
    (inside || !text.is_empty()).then_some(text).filter(|t| !t.is_empty())
}

/// Every section from `version` down (newest first), with headings, for the
/// full changelog view.
pub fn from(md: &str, version: &str) -> String {
    let v = version.trim_start_matches(['v', 'V']);
    let start = md
        .lines()
        .position(|l| l.strip_prefix("## ").is_some_and(|h| h.split_whitespace().next().unwrap_or("").trim_start_matches('v') == v))
        .unwrap_or(0);
    md.lines().skip(start).collect::<Vec<_>>().join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    const MD: &str = "# Changelog\n\nintro\n\n## 0.3.0 - 2026-12-17\n\n### New\n- A\n\n## 0.2.0 - 2026-12-16\n- B\n";

    #[test]
    fn finds_sections() {
        assert_eq!(section(MD, "0.3.0").unwrap(), "### New\n- A");
        assert_eq!(section(MD, "v0.2.0").unwrap(), "- B");
        assert!(section(MD, "0.9.0").is_none());
        assert!(from(MD, "0.2.0").starts_with("## 0.2.0"));
    }

    #[test]
    fn real_changelog_has_current_version() {
        let md = include_str!("../../../CHANGELOG.md");
        assert!(section(md, env!("CARGO_PKG_VERSION")).is_some(), "CHANGELOG.md needs a section for this version");
    }
}
