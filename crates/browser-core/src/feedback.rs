//! "Report a bug / suggest something": builds a pre-filled GitHub "new
//! issue" link. The person reviews it on GitHub and submits it with their
//! own account, so the browser carries no GitHub token.

/// Keep the link well under the length browsers and GitHub accept.
const MAX_BODY_CHARS: usize = 5000;

/// `kind` is "bug" or "idea". `system` is an optional block of version and
/// setup details, added only if the person left that box ticked.
pub fn issue_url(repo: &str, kind: &str, title: &str, text: &str, system: Option<&str>) -> String {
    let (label, prefix, heading) = if kind == "idea" {
        ("enhancement", "[Suggestion] ", "### Suggestion")
    } else {
        ("bug", "[Bug] ", "### What happened")
    };
    let title: String = title.trim().chars().take(120).collect();
    let text: String = text.trim().chars().take(MAX_BODY_CHARS).collect();
    let mut body = format!("{heading}\n\n{}\n", if text.is_empty() { "_(no details given)_" } else { &text });
    if let Some(sys) = system {
        body.push_str(&format!("\n### Details\n\n{sys}\n"));
    }
    body.push_str("\n_Sent from Rust Browser's feedback button._\n");
    format!(
        "https://github.com/{repo}/issues/new?labels={label}&title={}&body={}",
        encode(&format!("{prefix}{title}")),
        encode(&body)
    )
}

/// Percent-encode for a URL query value.
pub fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 3);
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bug_and_idea_links() {
        let u = issue_url("Lygion/RustBrowser", "bug", "Tabs & stuff", "It broke\nbadly", Some("- Version: 0.6.0"));
        assert!(u.starts_with("https://github.com/Lygion/RustBrowser/issues/new?labels=bug&title=%5BBug%5D%20Tabs%20%26%20stuff&body="));
        assert!(u.contains("It%20broke%0Abadly"));
        assert!(u.contains("Version%3A%200.6.0"));
        let i = issue_url("o/r", "idea", "Dark mode", "", None);
        assert!(i.contains("labels=enhancement&title=%5BSuggestion%5D%20Dark%20mode"));
        assert!(i.contains("no%20details%20given") && !i.contains("Details"));
    }

    #[test]
    fn long_text_is_capped() {
        let u = issue_url("o/r", "bug", "x", &"é".repeat(20_000), None);
        assert!(u.len() < 40_000);
    }
}
