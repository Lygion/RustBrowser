//! Anti-tracking helpers that don't depend on the engine.

/// Query parameters that exist only to track clicks across sites.
/// Removing them never changes what page you get.
const TRACKING_PARAMS: &[&str] = &[
    "utm_source", "utm_medium", "utm_campaign", "utm_term", "utm_content", "utm_id",
    "utm_name", "utm_cid", "utm_reader", "utm_viz_id", "utm_pubreferrer", "utm_swu",
    "fbclid", "gclid", "gclsrc", "dclid", "gbraid", "wbraid", "msclkid", "yclid",
    "twclid", "ttclid", "li_fat_id", "igshid", "igsh", "mc_cid", "mc_eid", "_hsenc",
    "_hsmi", "__hssc", "__hstc", "__hsfp", "hsCtaTracking", "mkt_tok", "oly_anon_id",
    "oly_enc_id", "vero_id", "vero_conv", "rb_clickid", "s_cid", "ef_id", "_openstat",
    "wickedid", "srsltid", "epik", "ScCid", "spm", "__twitter_impression",
];

/// Parameters that are trackers only on specific sites (`si` is YouTube's
/// and Spotify's share tracker, but a real parameter elsewhere).
const SITE_PARAMS: &[(&str, &str)] = &[
    ("youtube.com", "si"), ("youtu.be", "si"), ("spotify.com", "si"),
    ("amazon.", "pd_rd_r"), ("amazon.", "pd_rd_w"), ("amazon.", "pd_rd_wg"),
    ("amazon.", "pf_rd_r"), ("amazon.", "pf_rd_p"), ("amazon.", "ref_"),
];

/// Returns the URL without tracking parameters, or `None` if it had none.
pub fn strip_tracking_params(url: &str) -> Option<String> {
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return None;
    }
    let (base, frag) = match url.split_once('#') {
        Some((b, f)) => (b, Some(f)),
        None => (url, None),
    };
    let (path, query) = base.split_once('?')?;
    let host = crate::popular::host_of(url).unwrap_or("");
    let is_tracker = |key: &str| {
        TRACKING_PARAMS.iter().any(|p| p.eq_ignore_ascii_case(key))
            || SITE_PARAMS.iter().any(|(site, p)| host.contains(site) && key == *p)
    };
    let kept: Vec<&str> = query
        .split('&')
        .filter(|kv| !kv.is_empty())
        .filter(|kv| !is_tracker(kv.split('=').next().unwrap_or("")))
        .collect();
    if kept.len() == query.split('&').filter(|kv| !kv.is_empty()).count() {
        return None;
    }
    let mut out = path.to_string();
    if !kept.is_empty() {
        out.push('?');
        out.push_str(&kept.join("&"));
    }
    if let Some(f) = frag {
        out.push('#');
        out.push_str(f);
    }
    Some(out)
}

/// Hostname used for the per-site "blocking off" list: `www.` stripped, no port.
pub fn site_key(url: &str) -> Option<String> {
    let h = crate::popular::host_of(url)?;
    Some(h.split(':').next().unwrap_or(h).to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_trackers_keeps_real_params() {
        assert_eq!(
            strip_tracking_params("https://shop.com/item?id=5&utm_source=x&fbclid=abc#reviews").as_deref(),
            Some("https://shop.com/item?id=5#reviews")
        );
        assert_eq!(
            strip_tracking_params("https://a.com/?gclid=1").as_deref(),
            Some("https://a.com/")
        );
        assert_eq!(strip_tracking_params("https://a.com/?q=rust&page=2"), None);
        assert_eq!(strip_tracking_params("https://a.com/"), None);
    }

    #[test]
    fn site_specific_params() {
        assert_eq!(
            strip_tracking_params("https://youtu.be/abc?si=XYZ&t=30").as_deref(),
            Some("https://youtu.be/abc?t=30")
        );
        // `si` is a real parameter on other sites.
        assert_eq!(strip_tracking_params("https://example.com/?si=1"), None);
    }

    #[test]
    fn site_keys() {
        assert_eq!(site_key("https://www.YouTube.com:443/watch").as_deref(), Some("youtube.com"));
    }
}
