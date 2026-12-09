use std::time::{SystemTime, UNIX_EPOCH};

pub fn url_key(raw: &str) -> String {
    let trimmed = raw.trim();
    url::Url::parse(trimmed)
        .map(|u| u.to_string())
        .unwrap_or_else(|_| trimmed.to_string())
}

/// Checks a link that a person typed or edited, and returns it trimmed. Only web addresses can be
/// saved from the app, because only web addresses are opened from it.
pub fn web_link(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    let parsed = url::Url::parse(trimmed).map_err(|_| "Enter a valid link".to_string())?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err("Only http and https links can be saved".to_string());
    }
    if parsed.host_str().is_none() || !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("Enter a valid link".to_string());
    }
    Ok(trimmed.to_string())
}

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock is before the Unix epoch")
        .as_millis() as i64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_scheme_and_host_case() {
        assert_eq!(
            url_key("HTTPS://Example.COM/Path"),
            "https://example.com/Path"
        );
    }

    #[test]
    fn adds_trailing_slash_for_bare_origin() {
        assert_eq!(url_key("https://x.com"), "https://x.com/");
    }

    #[test]
    fn keeps_query_and_fragment() {
        assert_eq!(
            url_key("https://example.com/p?q=1#frag"),
            "https://example.com/p?q=1#frag"
        );
    }

    #[test]
    fn keeps_scheme_less_bookmarklet_style_input_as_is() {
        assert_eq!(
            url_key("  alert(document.cookie)  "),
            "alert(document.cookie)"
        );
    }

    #[test]
    fn javascript_bookmarklets_parse_as_opaque_urls() {
        assert_eq!(url_key("  javascript:alert(1)  "), "javascript:alert(1)");
    }

    #[test]
    fn web_links_are_trimmed_and_kept() {
        assert_eq!(
            web_link("  https://a.com/x?y=1 ").unwrap(),
            "https://a.com/x?y=1"
        );
        assert!(web_link("http://a.com").is_ok());
    }

    #[test]
    fn only_http_and_https_links_are_accepted() {
        for raw in [
            "javascript:alert(1)",
            "data:text/html,hi",
            "mailto:a@b.com",
            "file:///etc/passwd",
            "ftp://x.com",
            "example.com",
            "",
        ] {
            assert!(web_link(raw).is_err(), "{raw} should be refused");
        }
    }

    #[test]
    fn links_with_credentials_or_no_host_are_refused() {
        assert!(web_link("https://user:pw@a.com").is_err());
        assert!(web_link("https://").is_err());
    }
}
