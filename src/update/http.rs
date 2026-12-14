//! Synchronous WinHTTP transport for the update worker. NSH handles the
//! manifest, signature and archive verification above this layer.
use crate::web_url::WebUrl;
use std::{
    ffi::c_void,
    ptr::{null, null_mut},
    time::{Duration, Instant},
};
use url::{Position, Url};
use windows::{
    Win32::Networking::WinHttp::*,
    core::{HSTRING, PCWSTR, w},
};

struct Handle(*mut c_void);

impl Handle {
    fn new(raw: *mut c_void) -> Result<Self, ()> {
        if raw.is_null() {
            Err(())
        } else {
            Ok(Self(raw))
        }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: each handle is owned once, and children drop before parents.
        unsafe {
            let _ = WinHttpCloseHandle(self.0);
        }
    }
}

fn endpoint(raw: &str) -> Result<Url, ()> {
    // Reuse the reader's strict syntax and userinfo checks before parsing.
    let link = WebUrl::parse(raw).ok_or(())?;
    let url = Url::parse(link.as_str()).map_err(|_| ())?;
    if url.scheme() != "https" || url.port() == Some(0) {
        return Err(());
    }
    Ok(url)
}

fn stream(
    mut remaining: u64,
    mut read: impl FnMut(&mut [u8]) -> Result<usize, ()>,
    mut write: impl FnMut(&[u8]) -> Result<(), ()>,
) -> Result<(), ()> {
    let mut buffer = [0u8; 32 * 1024];
    loop {
        let count = read(&mut buffer)?;
        if count == 0 {
            return Ok(());
        }
        remaining = remaining.checked_sub(count as u64).ok_or(())?;
        write(&buffer[..count])?;
    }
}

#[derive(Debug)]
pub(super) enum Error {
    NotFound,
    Network,
}

impl From<()> for Error {
    fn from(_: ()) -> Self {
        Self::Network
    }
}

fn proxy_settings(
    job: &super::Transfer,
    url: &Url,
) -> Result<(WINHTTP_ACCESS_TYPE, Option<HSTRING>), Error> {
    #[cfg(feature = "pro")]
    {
        use crate::proxy::{Proxy, is_loopback, manual_address};
        match &job.proxy {
            Proxy::Direct => return Ok((WINHTTP_ACCESS_TYPE_NO_PROXY, None)),
            Proxy::Manual(value) => {
                if is_loopback(url) {
                    return Ok((WINHTTP_ACCESS_TYPE_NO_PROXY, None));
                }
                // WinHTTP expects a server:port pair, with no URL scheme.
                let address = manual_address(value).map_err(|_| Error::Network)?;
                let server = address.strip_prefix("http://").ok_or(Error::Network)?;
                return Ok((WINHTTP_ACCESS_TYPE_NAMED_PROXY, Some(HSTRING::from(server))));
            }
            Proxy::System => {}
        }
    }
    #[cfg(not(feature = "pro"))]
    let _ = (job, url);
    Ok((WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, None))
}

pub(super) fn get(
    job: &super::Transfer,
    url: &str,
    limit: u64,
    write: impl FnMut(&[u8]) -> Result<(), ()>,
) -> Result<(), Error> {
    let url = endpoint(url)?;
    let (access, proxy) = proxy_settings(job, &url)?;
    let host = HSTRING::from(url.host_str().ok_or(())?);
    let path = HSTRING::from(&url[Position::BeforePath..Position::AfterQuery]);
    let started = Instant::now();
    // SAFETY: all requests are synchronous. UTF-16 parameters live through
    // the calls, and each output pointer has the corresponding buffer size.
    unsafe {
        let session = Handle::new(WinHttpOpen(
            w!("PDF Reader Updater"),
            access,
            proxy
                .as_ref()
                .map_or(PCWSTR::null(), |s| PCWSTR(s.as_ptr())),
            PCWSTR::null(),
            0,
        ))?;
        WinHttpSetTimeouts(session.0, 5_000, 10_000, 10_000, 30_000).map_err(|_| ())?;
        let connection = Handle::new(WinHttpConnect(
            session.0,
            &host,
            url.port().unwrap_or(443),
            0,
        ))?;
        let request = Handle::new(WinHttpOpenRequest(
            connection.0,
            w!("GET"),
            &path,
            PCWSTR::null(),
            PCWSTR::null(),
            null(),
            WINHTTP_FLAG_SECURE | WINHTTP_FLAG_REFRESH | WINHTTP_FLAG_ESCAPE_DISABLE,
        ))?;
        for (option, value) in [
            (
                WINHTTP_OPTION_DISABLE_FEATURE,
                WINHTTP_DISABLE_COOKIES | WINHTTP_DISABLE_AUTHENTICATION,
            ),
            (
                WINHTTP_OPTION_REDIRECT_POLICY,
                WINHTTP_OPTION_REDIRECT_POLICY_DISALLOW_HTTPS_TO_HTTP,
            ),
        ] {
            WinHttpSetOption(Some(request.0), option, Some(&value.to_ne_bytes()))
                .map_err(|_| ())?;
        }
        let headers: Vec<_> = "Accept-Encoding: identity\r\n".encode_utf16().collect();
        WinHttpSendRequest(request.0, Some(&headers), None, 0, 0, 0).map_err(|_| ())?;
        WinHttpReceiveResponse(request.0, null_mut()).map_err(|_| ())?;
        let mut status = 0u32;
        let mut len = size_of::<u32>() as u32;
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some((&raw mut status).cast()),
            &mut len,
            null_mut(),
        )
        .map_err(|_| ())?;
        match status {
            200 => {}
            404 => return Err(Error::NotFound),
            _ => return Err(Error::Network),
        }
        stream(
            limit,
            |buffer| {
                // In addition to the per-read timeout, bound slow trickle responses.
                if started.elapsed() > Duration::from_secs(600) {
                    return Err(());
                }
                let mut count = 0;
                WinHttpReadData(
                    request.0,
                    buffer.as_mut_ptr().cast(),
                    buffer.len() as u32,
                    &mut count,
                )
                .map_err(|_| ())?;
                Ok(count as usize)
            },
            write,
        )
        .map_err(Error::from)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    #[cfg(feature = "pro")]
    #[test]
    fn pro_updates_apply_the_saved_proxy_to_feed_and_package_requests() {
        use crate::proxy::Proxy;
        let url = endpoint("https://github.com/test/latest-pro.json").unwrap();
        let mut job = super::super::Transfer::default();
        assert_eq!(
            proxy_settings(&job, &url).unwrap().0,
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY
        );
        job.proxy = Proxy::Direct;
        assert_eq!(
            proxy_settings(&job, &url).unwrap().0,
            WINHTTP_ACCESS_TYPE_NO_PROXY
        );
        job.proxy = Proxy::manual("http://127.0.0.1:7890").unwrap();
        let (access, server) = proxy_settings(&job, &url).unwrap();
        assert_eq!(access, WINHTTP_ACCESS_TYPE_NAMED_PROXY);
        assert_eq!(server.unwrap().to_string_lossy(), "127.0.0.1:7890");
        assert_eq!(
            proxy_settings(&job, &endpoint("https://localhost/").unwrap())
                .unwrap()
                .0,
            WINHTTP_ACCESS_TYPE_NO_PROXY
        );
        job.proxy = Proxy::Manual("invalid".into());
        assert!(proxy_settings(&job, &url).is_err());
    }

    #[test]
    fn updater_accepts_only_https_and_preserves_signed_queries() {
        for invalid in [
            "http://example.org/latest.json",
            "https:///example.org",
            "https://name:pw@example.org/",
            "https://@example.org/",
            "file:///C:/latest.json",
            "https://example.org:0/a",
            "https://example.org/a\r\nInjected: value",
        ] {
            assert!(endpoint(invalid).is_err(), "{invalid}");
        }
        let url = endpoint("https://example.org:8443/版本/a%20b.zip?token=a%2Fb+c&v=1#x").unwrap();
        assert_eq!(url.port(), Some(8443));
        assert_eq!(
            &url[Position::BeforePath..Position::AfterQuery],
            "/%E7%89%88%E6%9C%AC/a%20b.zip?token=a%2Fb+c&v=1"
        );
    }

    #[test]
    fn download_limit_applies_across_chunks_and_sink_errors_stop_reads() {
        let mut data = b"abcde".as_slice();
        let mut output = Vec::new();
        let result = stream(
            4,
            |buf| data.read(&mut buf[..2]).map_err(|_| ()),
            |bytes| {
                output.extend_from_slice(bytes);
                Ok(())
            },
        );
        assert!(result.is_err());
        assert_eq!(output, b"abcd");

        let mut data = b"abcde".as_slice();
        assert!(stream(5, |buf| data.read(buf).map_err(|_| ()), |_| Ok(())).is_ok());
        let mut data = b"abcde".as_slice();
        assert!(
            stream(
                5,
                |buf| data.read(&mut buf[..2]).map_err(|_| ()),
                |_| Err(())
            )
            .is_err()
        );
        assert_eq!(data, b"cde");
    }
}
