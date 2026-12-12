use nsh_core::open_url::MAX_URL_LEN;
use std::{cell::Cell, sync::Arc};
use url::Url;

/// A validated external destination. Update and download endpoints use the
/// stricter web-only parser. Only PDF links may also target the mail client.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WebUrl(Arc<str>);

impl serde::Serialize for WebUrl {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> serde::Deserialize<'de> for WebUrl {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Self::document(&raw).ok_or_else(|| serde::de::Error::custom("Invalid document URL"))
    }
}

impl WebUrl {
    pub(crate) fn document(raw: &str) -> Option<Self> {
        let (scheme, value) = raw.split_once(':')?;
        if !scheme.eq_ignore_ascii_case("mailto") {
            return Self::parse(raw);
        }
        if raw.len() > MAX_URL_LEN || raw.contains(['#', '\\']) || raw.chars().any(char::is_control)
        {
            return None;
        }
        let (address, query) = value.split_once('?').unwrap_or((value, ""));
        let (name, host) = address.split_once('@')?;
        if address.len() > 254
            || !(1..=64).contains(&name.len())
            || name.starts_with('.')
            || name.ends_with('.')
            || name.contains("..")
            || !name.chars().all(mail_local)
            || !host.contains('.')
            || !host.split('.').all(|label| {
                (1..=63).contains(&label.len())
                    && !label.starts_with('-')
                    && !label.ends_with('-')
                    && label
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            })
        {
            return None;
        }
        let mut destination = format!("mailto:{address}");
        // Do not allow an annotation to add hidden recipients, attachments,
        // arbitrary headers or command-line arguments. Re-encode the two
        // supported fields, treating '+' as a literal per mailto semantics.
        let mut params = url::form_urlencoded::Serializer::new(String::new());
        let (mut subject, mut body) = (false, false);
        for (key, value) in url::form_urlencoded::parse(query.replace('+', "%2B").as_bytes()) {
            let (key, seen) = match key.to_ascii_lowercase().as_str() {
                "subject" => ("subject", &mut subject),
                "body" => ("body", &mut body),
                _ => return None,
            };
            if std::mem::replace(seen, true) || value.chars().any(char::is_control) {
                return None;
            }
            params.append_pair(key, &value);
        }
        if subject || body {
            destination.push('?');
            destination.push_str(&params.finish().replace('+', "%20"));
        }
        (destination.len() <= MAX_URL_LEN).then(|| Self(Arc::from(destination)))
    }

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

pub(crate) fn mail_local(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '+' | '\'')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pdf_mail_links_are_limited_to_composing_a_message() {
        for (raw, expected) in [
            (
                "MAILTO:hello+pdf@test.example",
                "mailto:hello+pdf@test.example",
            ),
            (
                "mailto:test@a.co?subject=Hello%20C++&body=Hi",
                "mailto:test@a.co?subject=Hello%20C%2B%2B&body=Hi",
            ),
        ] {
            let link = WebUrl::document(raw).unwrap();
            assert_eq!(link.as_str(), expected);
            assert_eq!(WebUrl::document(link.as_str()).unwrap(), link);
            nsh_core::open_url::check_url(link.as_str()).unwrap();
            assert!(WebUrl::parse(raw).is_none());
        }
        for raw in [
            "mailto:",
            "mailto:user@",
            "mailto://abc@abc.com",
            "mailto:user@example..com",
            "mailto:.bad@test.com",
            "mailto:user@example.org,other@example.org",
            "mailto:a@example.org?subject=a%0DBcc:b@example.org",
            "mailto:a@example.org?bcc=a@b.com",
            "mailto:a@example.org?attach=C:/file",
            "mailto:a@example.org?body=a&body=b",
            "mailto:a@example.org?body=%00",
            "mailto:a@example.org\n",
            "javascript:alert(1)",
            "file:///c:/path",
        ] {
            assert!(WebUrl::document(raw).is_none(), "accepted {raw}");
        }
    }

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
