// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! HTTPS-only WinHTTP transport for the in-app updater.
//!
//! Redirects are disabled on the WinHTTP request; every `Location` value is parsed here and must
//! be an absolute HTTPS URL on the caller's host allowlist before the next request is issued.

use std::io;
use std::time::Duration;

#[cfg(windows)]
use std::ffi::c_void;
#[cfg(windows)]
use windows_sys::Win32::Foundation::{
    ERROR_INSUFFICIENT_BUFFER, ERROR_INVALID_PARAMETER, GetLastError,
};
#[cfg(windows)]
use windows_sys::Win32::Networking::WinHttp::{
    ERROR_WINHTTP_HEADER_NOT_FOUND, INTERNET_DEFAULT_HTTPS_PORT,
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_DISABLE_REDIRECTS, WINHTTP_FLAG_SECURE,
    WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2, WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_3,
    WINHTTP_OPTION_DISABLE_FEATURE, WINHTTP_OPTION_SECURE_PROTOCOLS, WINHTTP_QUERY_CUSTOM,
    WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE, WinHttpCloseHandle, WinHttpConnect,
    WinHttpOpen, WinHttpOpenRequest, WinHttpQueryDataAvailable, WinHttpQueryHeaders,
    WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetOption,
    WinHttpSetTimeouts,
};

const MAX_REDIRECTS: usize = 8;
const READ_CHUNK_BYTES: usize = 64 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct HttpsUrl {
    host: String,
    target: String,
}

impl HttpsUrl {
    pub(super) fn parse(raw: &str, allowed_hosts: &[&str]) -> io::Result<Self> {
        const SCHEME: &str = "https://";
        let Some(prefix) = raw.get(..SCHEME.len()) else {
            return Err(invalid("update URLs must use https"));
        };
        if !prefix.eq_ignore_ascii_case(SCHEME) {
            return Err(invalid("update URLs must use https"));
        }
        let rest = &raw[SCHEME.len()..];
        let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let authority = &rest[..authority_end];
        if authority.is_empty()
            || authority.contains('@')
            || authority.contains(':')
            || authority.bytes().any(|byte| !byte.is_ascii_graphic())
        {
            return Err(invalid("update URL authority is not a bare host name"));
        }
        let host = authority.to_ascii_lowercase();
        if !allowed_hosts
            .iter()
            .any(|allowed| host.eq_ignore_ascii_case(allowed))
        {
            return Err(invalid("update URL host is not allowlisted"));
        }
        let target = &rest[authority_end..];
        let target = target.split('#').next().unwrap_or_default();
        let target = if target.is_empty() {
            "/".to_string()
        } else if target.starts_with('?') {
            format!("/{target}")
        } else {
            target.to_string()
        };
        if target
            .bytes()
            .any(|byte| byte.is_ascii_control() || byte == b' ')
        {
            return Err(invalid("update URL target contains whitespace"));
        }
        Ok(Self { host, target })
    }
}

pub(super) struct Client {
    #[cfg(windows)]
    session: *mut c_void,
}

impl Client {
    pub(super) fn open(user_agent: &str, timeout: Duration) -> io::Result<Self> {
        #[cfg(windows)]
        {
            let agent = wide(user_agent);
            // SAFETY: `agent` is a null-terminated UTF-16 string kept alive for the call; null
            // proxy and bypass-list pointers select the configured system proxy.
            let session = unsafe {
                WinHttpOpen(
                    agent.as_ptr(),
                    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                    std::ptr::null(),
                    std::ptr::null(),
                    0,
                )
            };
            if session.is_null() {
                return Err(io::Error::last_os_error());
            }
            let client = Self { session };

            let mut protocols: u32 =
                WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2 | WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_3;
            // SAFETY: `client.session` is a live session handle and `protocols` is a single u32
            // matching the declared length.
            if unsafe {
                WinHttpSetOption(
                    client.session,
                    WINHTTP_OPTION_SECURE_PROTOCOLS,
                    (&raw const protocols).cast(),
                    size_of::<u32>() as u32,
                )
            } == 0
            {
                // SAFETY: reads the error left by the failed `WinHttpSetOption`.
                let code = unsafe { GetLastError() };
                if code != ERROR_INVALID_PARAMETER {
                    return Err(io::Error::from_raw_os_error(code as i32));
                }
                protocols = WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2;
                // SAFETY: `client.session` is a live session handle and `protocols` is a single u32
                // matching the declared length; older Windows builds reject the TLS 1.3 flag with
                // `ERROR_INVALID_PARAMETER`, so the retry pins the TLS 1.2 floor.
                if unsafe {
                    WinHttpSetOption(
                        client.session,
                        WINHTTP_OPTION_SECURE_PROTOCOLS,
                        (&raw const protocols).cast(),
                        size_of::<u32>() as u32,
                    )
                } == 0
                {
                    return Err(io::Error::last_os_error());
                }
            }

            let timeout = i32::try_from(timeout.as_millis()).unwrap_or(i32::MAX);
            // SAFETY: `client.session` is a live session handle and every timeout is a plain
            // millisecond value.
            if unsafe { WinHttpSetTimeouts(client.session, timeout, timeout, timeout, timeout) }
                == 0
            {
                return Err(io::Error::last_os_error());
            }
            Ok(client)
        }
        #[cfg(not(windows))]
        {
            let _ = (user_agent, timeout);
            Err(unsupported())
        }
    }

    pub(super) fn get(
        &self,
        url: &str,
        allowed_hosts: &[&str],
        headers: &[(&str, &str)],
        max_bytes: u64,
        mut on_chunk: impl FnMut(&[u8]) -> io::Result<()>,
    ) -> io::Result<u16> {
        let headers = header_block(headers)?;
        let mut url = HttpsUrl::parse(url, allowed_hosts)?;
        let mut hops = 0usize;
        loop {
            let (status, location) = self.request_once(&url, &headers, max_bytes, &mut on_chunk)?;
            if !(300..400).contains(&status) {
                return Ok(status);
            }
            let location = location.ok_or_else(|| invalid("redirect carries no Location"))?;
            if hops == MAX_REDIRECTS {
                return Err(invalid("too many update redirects"));
            }
            hops += 1;
            url = HttpsUrl::parse(&location, allowed_hosts)?;
        }
    }

    #[cfg(windows)]
    fn request_once(
        &self,
        url: &HttpsUrl,
        headers: &[u16],
        max_bytes: u64,
        on_chunk: &mut dyn FnMut(&[u8]) -> io::Result<()>,
    ) -> io::Result<(u16, Option<String>)> {
        let host = wide(&url.host);
        let target = wide(&url.target);
        let verb = wide("GET");
        // SAFETY: `self.session` is a live session handle and `host` is a null-terminated server
        // name kept alive across the call.
        let connect =
            unsafe { WinHttpConnect(self.session, host.as_ptr(), INTERNET_DEFAULT_HTTPS_PORT, 0) };
        if connect.is_null() {
            return Err(io::Error::last_os_error());
        }
        let connect = Handle(connect);
        // SAFETY: `connect` wraps a live connection handle; `verb` and `target` are
        // null-terminated strings kept alive across the call; null referrer and accept-type
        // pointers select the defaults; `WINHTTP_FLAG_SECURE` forces TLS.
        let request = unsafe {
            WinHttpOpenRequest(
                connect.0,
                verb.as_ptr(),
                target.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                WINHTTP_FLAG_SECURE,
            )
        };
        if request.is_null() {
            return Err(io::Error::last_os_error());
        }
        let request = Handle(request);

        let disabled: u32 = WINHTTP_DISABLE_REDIRECTS;
        // SAFETY: `request` is live and `disabled` is a single u32 matching the declared length.
        if unsafe {
            WinHttpSetOption(
                request.0,
                WINHTTP_OPTION_DISABLE_FEATURE,
                (&raw const disabled).cast(),
                size_of::<u32>() as u32,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }

        let (header_ptr, header_len) = if headers.is_empty() {
            (std::ptr::null(), 0)
        } else {
            (headers.as_ptr(), u32::MAX)
        };
        // SAFETY: `request` is live; `header_ptr` is either null with length 0 or a
        // null-terminated header block that `u32::MAX` lets WinHTTP measure; no body is sent.
        if unsafe {
            WinHttpSendRequest(request.0, header_ptr, header_len, std::ptr::null(), 0, 0, 0)
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: the request was sent and `request` stays live across the call.
        if unsafe { WinHttpReceiveResponse(request.0, std::ptr::null_mut()) } == 0 {
            return Err(io::Error::last_os_error());
        }

        let status = query_status(request.0)?;
        if (300..400).contains(&status) {
            return Ok((status, query_location(request.0)?));
        }
        if (200..300).contains(&status) {
            read_body(request.0, max_bytes, on_chunk)?;
        }
        Ok((status, None))
    }

    #[cfg(not(windows))]
    fn request_once(
        &self,
        _url: &HttpsUrl,
        _headers: &[u16],
        _max_bytes: u64,
        _on_chunk: &mut dyn FnMut(&[u8]) -> io::Result<()>,
    ) -> io::Result<(u16, Option<String>)> {
        Err(unsupported())
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        #[cfg(windows)]
        if !self.session.is_null() {
            // SAFETY: the session handle was returned by `WinHttpOpen` and is closed exactly once.
            unsafe {
                WinHttpCloseHandle(self.session);
            }
        }
    }
}

#[cfg(windows)]
struct Handle(*mut c_void);

#[cfg(windows)]
impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: the handle was returned by WinHTTP and is closed exactly once here.
            unsafe {
                WinHttpCloseHandle(self.0);
            }
        }
    }
}

#[cfg(windows)]
fn query_status(request: *mut c_void) -> io::Result<u16> {
    let mut status = 0u32;
    let mut length = size_of::<u32>() as u32;
    // SAFETY: `request` is live, `status` is a writable u32 and `length` its byte size.
    if unsafe {
        WinHttpQueryHeaders(
            request,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            std::ptr::null(),
            (&raw mut status).cast(),
            &raw mut length,
            std::ptr::null_mut(),
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    u16::try_from(status).map_err(|_| invalid("HTTP status code is out of range"))
}

#[cfg(windows)]
fn query_location(request: *mut c_void) -> io::Result<Option<String>> {
    let name = wide("Location");
    let mut length = 0u32;
    // SAFETY: `request` is live, `name` is a null-terminated header name and a null buffer asks
    // WinHTTP for the required byte count.
    let found = unsafe {
        WinHttpQueryHeaders(
            request,
            WINHTTP_QUERY_CUSTOM,
            name.as_ptr(),
            std::ptr::null_mut(),
            &raw mut length,
            std::ptr::null_mut(),
        )
    };
    if found == 0 {
        // SAFETY: the failed query set the thread-local last-error value.
        let code = unsafe { GetLastError() };
        if code == ERROR_WINHTTP_HEADER_NOT_FOUND {
            return Ok(None);
        }
        if code != ERROR_INSUFFICIENT_BUFFER {
            return Err(io::Error::from_raw_os_error(code as i32));
        }
    }
    if length == 0 {
        return Ok(None);
    }
    let mut buffer = vec![0u16; (length as usize).div_ceil(2)];
    // SAFETY: `buffer` is writable for `length` bytes and `request` is live.
    if unsafe {
        WinHttpQueryHeaders(
            request,
            WINHTTP_QUERY_CUSTOM,
            name.as_ptr(),
            buffer.as_mut_ptr().cast(),
            &raw mut length,
            std::ptr::null_mut(),
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    let units = (length as usize / 2).min(buffer.len());
    let text = String::from_utf16_lossy(&buffer[..units]);
    let text = text.trim_end_matches('\0').trim();
    Ok((!text.is_empty()).then(|| text.to_string()))
}

#[cfg(windows)]
fn read_body(
    request: *mut c_void,
    max_bytes: u64,
    on_chunk: &mut dyn FnMut(&[u8]) -> io::Result<()>,
) -> io::Result<()> {
    let mut buffer = vec![0u8; READ_CHUNK_BYTES];
    let mut total = 0u64;
    loop {
        let mut available = 0u32;
        // SAFETY: `request` is live and `available` is a writable u32.
        if unsafe { WinHttpQueryDataAvailable(request, &raw mut available) } == 0 {
            return Err(io::Error::last_os_error());
        }
        if available == 0 {
            return Ok(());
        }
        let to_read = available.min(READ_CHUNK_BYTES as u32);
        let mut read = 0u32;
        // SAFETY: `request` is live and `buffer` is writable for `to_read` bytes.
        if unsafe { WinHttpReadData(request, buffer.as_mut_ptr().cast(), to_read, &raw mut read) }
            == 0
        {
            return Err(io::Error::last_os_error());
        }
        if read == 0 {
            return Ok(());
        }
        total = next_total(total, read as usize, max_bytes)
            .ok_or_else(|| invalid("update response exceeds its size cap"))?;
        on_chunk(&buffer[..read as usize])?;
    }
}

fn next_total(total: u64, chunk_len: usize, max_bytes: u64) -> Option<u64> {
    total
        .checked_add(chunk_len as u64)
        .filter(|&next| next <= max_bytes)
}

fn header_block(headers: &[(&str, &str)]) -> io::Result<Vec<u16>> {
    let mut block = String::new();
    for (name, value) in headers {
        if name.is_empty()
            || !name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
            || value
                .bytes()
                .any(|byte| byte == b'\r' || byte == b'\n' || byte == 0)
        {
            return Err(invalid("invalid update request header"));
        }
        block.push_str(name);
        block.push_str(": ");
        block.push_str(value);
        block.push_str("\r\n");
    }
    Ok(wide(&block))
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn invalid(reason: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason)
}

#[cfg(not(windows))]
fn unsupported() -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, "WinHTTP requires Windows")
}

#[cfg(test)]
mod tests {
    use super::{HttpsUrl, MAX_REDIRECTS, header_block, next_total};
    use std::io::ErrorKind;

    const HOSTS: &[&str] = &["github.com", "objects.githubusercontent.com"];

    #[test]
    fn redirect_targets_must_be_absolute_https_urls_on_an_allowlisted_host() {
        let url = HttpsUrl::parse(
            "https://github.com/zyyyyynnn/Cairn/releases/download/v1/CairnSetup.exe?x=1#frag",
            HOSTS,
        )
        .expect("allowlisted URL");
        assert_eq!(url.host, "github.com");
        assert_eq!(
            url.target,
            "/zyyyyynnn/Cairn/releases/download/v1/CairnSetup.exe?x=1"
        );

        for rejected in [
            "http://github.com/CairnSetup.exe",
            "https://evil.invalid/CairnSetup.exe",
            "https://evil-github.com/CairnSetup.exe",
            "https://user@github.com/CairnSetup.exe",
            "https://github.com:8443/CairnSetup.exe",
            "https://github.com./CairnSetup.exe",
            "/CairnSetup.exe",
            "CairnSetup.exe",
            "https://github.com/ Cai rnSetup.exe",
        ] {
            let err =
                HttpsUrl::parse(rejected, HOSTS).expect_err("redirect target must be rejected");
            assert!(matches!(err.kind(), ErrorKind::InvalidData), "{rejected}");
        }
        assert_eq!(MAX_REDIRECTS, 8);
    }

    #[test]
    fn request_headers_reject_line_breaks_and_unknown_names() {
        let block = header_block(&[("Accept", "application/vnd.github+json")]).expect("headers");
        assert_eq!(block.last(), Some(&0));
        assert_eq!(
            String::from_utf16_lossy(&block[..block.len() - 1]),
            "Accept: application/vnd.github+json\r\n"
        );
        let err = header_block(&[("Accept", "a\r\nHost: evil")])
            .expect_err("header injection must be rejected");
        assert!(matches!(err.kind(), ErrorKind::InvalidData));
        let err =
            header_block(&[("Bad Name", "value")]).expect_err("bad header name must be rejected");
        assert!(matches!(err.kind(), ErrorKind::InvalidData));
        let err = header_block(&[("Accept", "value\0tail")])
            .expect_err("NUL in a header value must be rejected");
        assert!(matches!(err.kind(), ErrorKind::InvalidData));
    }

    #[test]
    fn the_size_cap_is_inclusive_and_rejects_overflow() {
        assert_eq!(next_total(0, 10, 10), Some(10));
        assert_eq!(next_total(10, 1, 10), None);
        assert_eq!(next_total(u64::MAX, 1, u64::MAX), None);
    }
}
