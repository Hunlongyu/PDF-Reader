//! Per-request proxy selection for Pro. Never alter process-wide proxy settings.
use url::{Host, Url};

const INVALID: &str = "pro.proxy.invalid";

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) enum Proxy {
    #[default]
    System,
    Direct,
    Manual(String),
}

impl Proxy {
    pub(crate) const KEY: &'static str = "reader.pro.proxy.v1";

    pub(crate) fn saved() -> Self {
        nsh_core::storage::Storage::get_item(Self::KEY)
            .and_then(|json| serde_json::from_str(&json).ok())
            .unwrap_or_default()
    }

    pub(crate) fn manual(url: &str) -> Result<Self, &'static str> {
        manual_address(url).map(Self::Manual)
    }

    /// Pass a fresh builder and the actual destination, including on redirects.
    pub(crate) fn configure(
        &self,
        builder: ureq::AgentBuilder,
        target: &str,
    ) -> Result<ureq::AgentBuilder, &'static str> {
        let target = Url::parse(target).map_err(|_| INVALID)?;
        let builder = builder.try_proxy_from_env(false);
        let proxy = self.resolve(&target, |key| std::env::var(key).ok(), system_settings)?;
        Ok(match proxy {
            Some(proxy) => builder.proxy(proxy),
            None => builder,
        })
    }

    fn resolve(
        &self,
        target: &Url,
        env: impl Fn(&str) -> Option<String>,
        settings: impl FnOnce() -> Option<(String, String)>,
    ) -> Result<Option<ureq::Proxy>, &'static str> {
        if !target.has_host() {
            return Err(INVALID);
        }
        if is_loopback(target) || *self == Self::Direct {
            return Ok(None);
        }
        let server = if let Self::Manual(value) = self {
            // Revalidate on use: profile files can be edited outside the app.
            manual_address(value)?
        } else {
            let var = |key: &str| {
                env(key)
                    .filter(|v| !v.trim().is_empty())
                    .or_else(|| env(&key.to_ascii_lowercase()).filter(|v| !v.trim().is_empty()))
            };
            if var("NO_PROXY").is_some_and(|list| bypass(target, &list, true)) {
                return Ok(None);
            }
            if let Some(server) = (target.scheme() == "https")
                .then(|| var("HTTPS_PROXY"))
                .flatten()
                .or_else(|| var("ALL_PROXY"))
                .or_else(|| var("HTTP_PROXY"))
            {
                server
            } else {
                let Some((servers, exceptions)) = settings() else {
                    return Ok(None);
                };
                if bypass(target, &exceptions, false) {
                    return Ok(None);
                }
                let Some(server) = select_server(&servers, target.scheme()) else {
                    return Ok(None);
                };
                server.to_owned()
            }
        };
        ureq::Proxy::new(server).map(Some).map_err(|_| INVALID)
    }
}

pub(crate) fn is_loopback(target: &Url) -> bool {
    match target.host() {
        Some(Host::Domain(name)) => {
            let name = name.trim_end_matches('.');
            name == "localhost" || name.ends_with(".localhost")
        }
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => {
            ip.is_loopback() || ip.to_ipv4_mapped().is_some_and(|v| v.is_loopback())
        }
        None => false,
    }
}

pub(crate) fn manual_address(input: &str) -> Result<String, &'static str> {
    // ureq 2.x splits proxy hosts at the first colon and silently defaults malformed
    // ports to 80. Only pass an unambiguous HTTP CONNECT address to it.
    let address = input.trim_matches(' ');
    let authority = match address.split_once("://") {
        Some((scheme, rest)) if scheme.eq_ignore_ascii_case("http") => rest,
        Some(_) => return Err(INVALID),
        None => address,
    };
    let (host, port) = authority.split_once(':').ok_or(INVALID)?;
    if !port.bytes().all(|b| b.is_ascii_digit())
        || host.is_empty()
        || host.len() > 253
        || host.split('.').any(|part| {
            part.is_empty()
                || part.len() > 63
                || part.starts_with('-')
                || part.ends_with('-')
                || !part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
    {
        return Err(INVALID);
    }
    let port = port.parse::<u16>().ok().filter(|v| *v > 0).ok_or(INVALID)?;
    let parsed = Host::parse(host).map_err(|_| INVALID)?;
    if !host.eq_ignore_ascii_case(&parsed.to_string()) {
        return Err(INVALID);
    }
    Ok(format!("http://{parsed}:{port}"))
}

// Windows accepts either one server for all protocols or a per-scheme list.
fn select_server<'a>(servers: &'a str, scheme: &str) -> Option<&'a str> {
    let mut fallback = None;
    for entry in servers.split([';', ' ', '\t']).filter(|s| !s.is_empty()) {
        match entry.split_once('=') {
            Some((kind, value)) if kind.eq_ignore_ascii_case(scheme) => return Some(value),
            None if fallback.is_none() => fallback = Some(entry),
            _ => {}
        }
    }
    fallback
}

fn bypass(target: &Url, list: &str, env: bool) -> bool {
    let host = target.host_str().unwrap_or_default().trim_end_matches('.');
    list.split([';', ',', ' ', '\t'])
        .filter(|r| !r.is_empty())
        .any(|rule| {
            let rule = rule.to_ascii_lowercase();
            if rule == "<local>" {
                return !host.contains(['.', ':']);
            }
            let rule = match rule.split_once("://") {
                Some((scheme, rest)) if scheme == target.scheme() => rest,
                Some(_) => return false,
                None => &rule,
            };
            let rule = match rule.rsplit_once(':') {
                Some((pattern, port)) if !pattern.contains(':') || pattern.ends_with(']') => {
                    if port.parse::<u16>().ok() != target.port_or_known_default() {
                        return false;
                    }
                    pattern
                }
                _ => rule,
            };
            if env && !rule.contains('*') {
                let domain = rule.trim_start_matches('.');
                return host == domain
                    || host.strip_suffix(domain).is_some_and(|s| s.ends_with('.'));
            }
            // Windows exceptions are anchored host globs, including internal wildcards.
            let mut parts = rule.split('*');
            let Some(mut rest) = host.strip_prefix(parts.next().unwrap()) else {
                return false;
            };
            let Some(last) = parts.next_back() else {
                return rest.is_empty();
            };
            for part in parts {
                let Some((_, tail)) = rest.split_once(part) else {
                    return false;
                };
                rest = tail;
            }
            rest.ends_with(last)
        })
}

#[cfg(not(windows))]
fn system_settings() -> Option<(String, String)> {
    None
}

#[cfg(windows)]
fn system_settings() -> Option<(String, String)> {
    use windows::Win32::{
        Foundation::{GlobalFree, HGLOBAL},
        Networking::WinHttp::{
            WINHTTP_CURRENT_USER_IE_PROXY_CONFIG, WinHttpGetIEProxyConfigForCurrentUser,
        },
    };
    let mut config = WINHTTP_CURRENT_USER_IE_PROXY_CONFIG::default();
    // SAFETY: WinHTTP returns owned, NUL-terminated UTF-16 strings on success.
    // Copy the manual settings and release all three allocations, including PAC.
    unsafe {
        WinHttpGetIEProxyConfigForCurrentUser(&mut config).ok()?;
        let read =
            |s: windows::core::PWSTR| (!s.is_null()).then(|| String::from_utf16_lossy(s.as_wide()));
        let servers = read(config.lpszProxy);
        let exceptions = read(config.lpszProxyBypass).unwrap_or_default();
        for s in [
            config.lpszProxy,
            config.lpszProxyBypass,
            config.lpszAutoConfigUrl,
        ] {
            if !s.is_null() {
                let _ = GlobalFree(Some(HGLOBAL(s.as_ptr().cast())));
            }
        }
        servers.map(|s| (s, exceptions))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manual_requires_an_unambiguous_host_and_port() {
        assert!(Proxy::manual("127.0.0.1:7890").is_ok());
        assert!(Proxy::manual("HTTP://Proxy.Example:80") == Proxy::manual("proxy.example:80"));
        for value in [
            "",
            "server",
            ":8080",
            "server:",
            "server:+80",
            "server:0",
            "server:65536",
            "https://server:80",
            "socks5://server:1080",
            "user:secret@server:80",
            "http://@server:80",
            "http://user@server:80",
            "server:80/path",
            "server:80#x",
            "server:80?x",
            "bad host:80",
            "127.0.0.300:80",
            "127.1:80",
            "[::1]:80",
            "server:80\r\nX: 123",
            "host%40domain:80",
            "host..name:80",
        ] {
            assert_eq!(Proxy::manual(value), Err(INVALID));
        }
    }

    #[test]
    fn loopback_and_direct_never_consult_proxy_settings() {
        for proxy in [
            Proxy::System,
            Proxy::Direct,
            Proxy::manual("proxy.example:80").unwrap(),
        ] {
            for url in [
                "http://localhost:8000",
                "https://LOCALHOST.",
                "http://a.localhost",
                "http://127.1.2.3",
                "http://[::1]",
                "http://[::ffff:127.0.0.1]",
            ] {
                assert!(
                    proxy
                        .resolve(
                            &Url::parse(url).unwrap(),
                            |_| unreachable!(),
                            || unreachable!()
                        )
                        .unwrap()
                        .is_none()
                );
            }
        }
        let url = Url::parse("https://service.example").unwrap();
        assert!(
            Proxy::Direct
                .resolve(&url, |_| unreachable!(), || unreachable!())
                .unwrap()
                .is_none()
        );
        assert!(
            Proxy::Manual("invalid".into())
                .configure(ureq::builder(), url.as_str())
                .is_err()
        );
    }

    #[test]
    fn environment_proxy_and_no_proxy_take_precedence() {
        let url = Url::parse("https://api.example.org/").unwrap();
        let env = |key: &str| match key {
            "HTTPS_PROXY" => Some("http://secure:8080".into()),
            "ALL_PROXY" => Some("http://general:8080".into()),
            "no_proxy" => Some("localhost,notexample.org,example.org:80".into()),
            _ => None,
        };
        let proxy = Proxy::System.resolve(&url, env, || unreachable!()).unwrap();
        assert!(proxy == Some(ureq::Proxy::new("secure:8080").unwrap()));
        let exempt = |key: &str| (key == "NO_PROXY").then(|| "example.org:443".into());
        assert!(
            Proxy::System
                .resolve(&url, exempt, || unreachable!())
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn windows_servers_and_exceptions_are_per_destination() {
        let settings = || {
            Some((
                "http=one:80;HTTPS=two:81".into(),
                "<local>;*.EXAMPLE.NET;cdn*.example.org:443".into(),
            ))
        };
        let resolve = |s: &str| {
            Proxy::System
                .resolve(&Url::parse(s).unwrap(), |_| None, settings)
                .unwrap()
        };
        assert!(resolve("https://source.example.org") == Some(ureq::Proxy::new("two:81").unwrap()));
        assert!(resolve("http://cdn1.example.org") == Some(ureq::Proxy::new("one:80").unwrap()));
        assert!(resolve("https://cdn1.example.org").is_none());
        assert!(resolve("https://sub.example.net").is_none());
        assert!(resolve("https://intranet").is_none());
        assert!(resolve("https://sub.example.net.evil").is_some());
        assert!(select_server("http=one:80", "https").is_none());
        assert!(select_server("one:80", "https").is_some());
    }
}
