use nsh_core::open_url::MAX_URL_LEN;
use std::{cell::Cell, sync::Arc};
use url::Url;

/// A web destination from a PDF, suitable for the system browser.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WebUrl(Arc<str>);

impl WebUrl {
    pub(crate) fn parse(raw: &str) -> Option<Self> {
        if raw.len() > MAX_URL_LEN
            || raw
                .chars()
                .any(|c| c == '\\' || c.is_whitespace() || c.is_control())
        {
            return None;
        }

        // The URL parser normally repairs missing or extra slashes, malformed
        // escapes and empty userinfo. Refuse these and embedded credentials.
        let violation = Cell::new(false);
        let url = Url::options()
            .syntax_violation_callback(Some(&|_| violation.set(true)))
            .parse(raw)
            .ok()?;
        if violation.get()
            || !matches!(url.scheme(), "http" | "https")
            || !url.has_host()
            || url
                .domain()
                .is_some_and(|d| d.starts_with('.') || d.contains(".."))
            || url.as_str().len() > MAX_URL_LEN
        {
            return None;
        }
        Some(Self(Arc::from(url.as_str())))
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_web_links_and_preserves_the_destination() {
        for (raw, expected) in [
            (
                "HTTPS://WWW.SANTAK.COM.CN:443/page/santak-downloads.html",
                "https://www.santak.com.cn/page/santak-downloads.html",
            ),
            (
                "http://127.0.0.1:8080/手册?q=a%20b&v=1#p5",
                "http://127.0.0.1:8080/%E6%89%8B%E5%86%8C?q=a%20b&v=1#p5",
            ),
            ("https://[::1]", "https://[::1]/"),
            ("https://例子.测试", "https://xn--fsqu00a.xn--0zwm56d/"),
        ] {
            let link = WebUrl::parse(raw).unwrap();
            assert_eq!(link.as_str(), expected);
            assert_eq!(WebUrl::parse(link.as_str()).unwrap(), link);
            nsh_core::open_url::check_url(link.as_str()).unwrap();
        }
    }

    #[test]
    fn refuses_non_web_credentials_and_malformed_links() {
        for raw in [
            "",
            "/page",
            "//example.org",
            "file:///C:/document.pdf",
            "javascript:alert(1)",
            "mailto:user@example.org",
            "custom://example.org",
            "https:example.org",
            "https:/example.org",
            "https:///example.org",
            "https://",
            "https://.",
            "https://a..b",
            "https://example.org:65536",
            "https://@example.org",
            "https://me@example.org",
            "https://me:secret@example.org",
            "https://example.org\\path",
            "https://example.org/\0",
            "https://example.org/\r\n",
            " https://example.org",
            "https://example.org/a b",
            "https://example.org/a\u{a0}b",
            "https://example.org/%xx",
        ] {
            assert!(WebUrl::parse(raw).is_none(), "accepted {raw:?}");
        }
    }

    #[test]
    fn limits_both_input_and_serialized_bytes_without_truncation() {
        let prefix = "https://example.org/";
        let limit = format!("{prefix}{}", "a".repeat(MAX_URL_LEN - prefix.len()));
        assert_eq!(WebUrl::parse(&limit).unwrap().as_str(), limit);
        assert!(WebUrl::parse(&format!("{limit}a")).is_none());
        let expanded = format!("{prefix}{}", "文".repeat(MAX_URL_LEN / 4));
        assert!(expanded.len() < MAX_URL_LEN);
        assert!(WebUrl::parse(&expanded).is_none());
    }
}
