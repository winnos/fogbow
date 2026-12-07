//! Detect the first complete loopback URL in one pipe's output.
use std::{borrow::Cow, net::IpAddr, str};

const MAX_URL_BYTES: usize = 2048;

#[derive(Default)]
enum Escape {
    #[default]
    Text,
    Start,
    Csi,
    Osc,
    OscEnd,
}

#[derive(Default)]
pub(crate) struct Scanner {
    token: Vec<u8>,
    escape: Escape,
    discarded: bool,
    found: bool,
}

impl Scanner {
    pub(crate) fn feed(&mut self, bytes: &[u8]) -> Option<String> {
        if self.found {
            return None;
        }
        for &byte in bytes {
            self.escape = match (&self.escape, byte) {
                (Escape::Start, b'[') => Escape::Csi,
                (Escape::Start, b']') => Escape::Osc,
                (Escape::Csi, 0x20..=0x3f) => Escape::Csi,
                (Escape::Csi, 0x40..=0x7e) => Escape::Text,
                (Escape::Osc | Escape::OscEnd, 0x07) | (Escape::OscEnd, b'\\') => Escape::Text,
                (Escape::Osc | Escape::OscEnd, 0x1b) => Escape::OscEnd,
                (Escape::Osc | Escape::OscEnd, _) => Escape::Osc,
                (_, 0x1b) => Escape::Start,
                (state, _) => {
                    self.discarded |= !matches!(state, Escape::Text);
                    if matches!(byte, b' ' | b'\t' | b'\r' | b'\n') {
                        if let Some(url) = self.finish_token() {
                            return Some(url);
                        }
                    } else if !self.discarded {
                        if self.token.len() == MAX_URL_BYTES {
                            self.discarded = true;
                        } else {
                            self.token.push(byte);
                        }
                    }
                    Escape::Text
                }
            };
        }
        None
    }

    pub(crate) fn finish(&mut self) -> Option<String> {
        if self.found || !matches!(self.escape, Escape::Text) {
            return None;
        }
        self.finish_token()
    }

    fn finish_token(&mut self) -> Option<String> {
        let url = if self.discarded {
            None
        } else {
            str::from_utf8(&self.token).ok().and_then(|token| {
                // webpack-dev-server separates addresses with a comma.
                let token = token.strip_suffix(',').unwrap_or(token);
                run_authority(token)?;
                Some(token.to_owned())
            })
        };
        self.token.clear();
        self.discarded = false;
        self.found = url.is_some();
        url
    }
}

struct Authority<'a> {
    host_start: usize,
    host: &'a str,
    port: u16,
}

impl Authority<'_> {
    fn ip(&self) -> Option<IpAddr> {
        if let Some(ipv6) = self.host.strip_prefix('[') {
            ipv6.strip_suffix(']')?.parse().ok().map(IpAddr::V6)
        } else {
            self.host.parse().ok().map(IpAddr::V4)
        }
    }

    fn normalize_wildcard<'a>(&self, url: &'a str) -> Cow<'a, str> {
        if self.ip().is_some_and(|ip| ip.is_unspecified()) {
            Cow::Owned(format!(
                "{}localhost{}",
                &url[..self.host_start],
                &url[self.host_start + self.host.len()..],
            ))
        } else {
            Cow::Borrowed(url)
        }
    }
}

// Split out the full host before applying a caller's host policy. Browsers can
// treat backslash as a slash and "localhost@host" as userinfo.
fn authority(url: &str) -> Option<Authority<'_>> {
    let (host_start, default_port) = if url.starts_with("https://") {
        ("https://".len(), 443)
    } else {
        url.strip_prefix("http://")?;
        ("http://".len(), 80)
    };
    if url.len() > MAX_URL_BYTES
        || url.contains('\\')
        || url.chars().any(|ch| {
            ch.is_control()
                || ch.is_whitespace()
                || matches!(ch, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
    {
        return None;
    }

    let authority = url[host_start..].split(['/', '?', '#']).next()?;
    let host_end = if authority.starts_with('[') {
        authority.find(']')? + 1
    } else {
        authority.find(':').unwrap_or(authority.len())
    };
    let (host, suffix) = authority.split_at(host_end);
    let port = if suffix.is_empty() {
        default_port
    } else {
        let port = suffix.strip_prefix(':')?;
        if !port.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        port.parse().ok()?
    };
    Some(Authority {
        host_start,
        host,
        port,
    })
}

fn run_authority(url: &str) -> Option<Authority<'_>> {
    let authority = authority(url)?;
    matches!(
        authority.host,
        "localhost" | "127.0.0.1" | "[::1]" | "0.0.0.0"
    )
    .then_some(authority)
}

pub(crate) fn browser_url(url: &str) -> Option<Cow<'_, str>> {
    Some(run_authority(url)?.normalize_wildcard(url))
}

pub(crate) fn listener_url(url: &str, address: IpAddr, port: u16) -> Option<&str> {
    let authority = authority(url)?;
    if authority.port != port {
        return None;
    }
    let accepts_loopback = address.is_loopback() || address.is_unspecified();
    if authority.host.eq_ignore_ascii_case("localhost") {
        return accepts_loopback.then_some(url);
    }
    let host = authority.ip()?;
    (host == address
        || (host.is_loopback() && accepts_loopback)
        || (host.is_unspecified() && address.is_unspecified()))
    .then_some(url)
}

pub(crate) fn listener_browser_url(url: &str) -> Option<Cow<'_, str>> {
    let authority = authority(url)?;
    (authority.host.eq_ignore_ascii_case("localhost") || authority.ip().is_some())
        .then(|| authority.normalize_wildcard(url))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vite_local_line_is_detected() {
        let output = concat!(
            "\x1b[32m  VITE\x1b[0m v7.2.2  ready in 184 ms\r\n\r\n",
            "  \x1b[32m➜\x1b[0m  Local:   \x1b[36mhttp://localhost:5173/\x1b[0m\r\n",
            "  ➜  Network: use --host to expose\r\n",
        );
        assert_eq!(
            Scanner::default().feed(output.as_bytes()).as_deref(),
            Some("http://localhost:5173/")
        );
    }

    #[test]
    fn webpack_dev_server_loopback_line_is_detected() {
        let output = concat!(
            "<i> [webpack-dev-server] Project is running at:\n",
            "<i> [webpack-dev-server] Loopback: http://localhost:8080/, http://[::1]:8080/\n",
            "<i> [webpack-dev-server] On Your Network (IPv4): http://192.168.1.10:8080/\n",
        );
        assert_eq!(
            Scanner::default().feed(output.as_bytes()).as_deref(),
            Some("http://localhost:8080/")
        );
        assert_eq!(
            Scanner::default()
                .feed(b"Loopback: http://[::1]:8080/\n")
                .as_deref(),
            Some("http://[::1]:8080/")
        );
    }

    #[test]
    fn a_url_split_across_two_chunks_is_detected() {
        let output = b"Local: https://127.0.0.1:1234/path?q=1#end\n";
        for split in 0..output.len() {
            let mut scanner = Scanner::default();
            assert_eq!(scanner.feed(&output[..split]), None);
            assert_eq!(
                scanner.feed(&output[split..]).as_deref(),
                Some("https://127.0.0.1:1234/path?q=1#end")
            );
        }
    }

    #[test]
    fn colour_codes_inside_the_url_are_ignored() {
        let mut scanner = Scanner::default();
        assert_eq!(scanner.feed(b"http://local\x1b[3"), None);
        assert_eq!(scanner.feed(b"6mhost:\x1b]0;ignored\x1b"), None);
        assert_eq!(
            scanner.feed(b"\\5173/\x1b[0m\n").as_deref(),
            Some("http://localhost:5173/")
        );
    }

    #[test]
    fn only_the_first_url_is_kept() {
        let mut scanner = Scanner::default();
        assert_eq!(
            scanner
                .feed(b"http://localhost/ https://localhost:443/\n")
                .as_deref(),
            Some("http://localhost/")
        );
        assert_eq!(scanner.feed(b"http://localhost:8080/\n"), None);
    }

    #[test]
    fn network_and_public_hosts_are_ignored() {
        assert_eq!(
            Scanner::default().feed(b"http://192.168.1.10/ https://example.com/ http://[::]/\n"),
            None
        );
    }

    #[test]
    fn userinfo_and_lookalike_hosts_are_rejected() {
        for url in [
            "http://localhost@evil.example/",
            "http://127.0.0.1:80@evil.example/",
            "http://user@localhost/",
            "http://localhost.evil.example/",
            "http://127.0.0.1.evil.example/",
            "http://localhost%2eevil.example/",
            "http://localhost\\@evil.example/",
            "http://localhost.evil.example\0/",
            "http://local\u{85}host/",
            "http://localhost/\u{202e}exe",
        ] {
            assert_eq!(
                Scanner::default().feed(format!("{url}\n").as_bytes()),
                None,
                "{url:?}"
            );
            assert_eq!(browser_url(url), None, "{url:?}");
        }
    }

    #[test]
    fn a_port_must_be_numeric() {
        assert_eq!(
            Scanner::default()
                .feed(b"http://localhost:abc/ http://localhost:/ http://localhost:65536/\n"),
            None
        );
    }

    #[test]
    fn a_zero_address_opens_as_localhost() {
        let printed = "http://0.0.0.0:5173/a?host=0.0.0.0#b";
        let url = Scanner::default()
            .feed(format!("{printed}\n").as_bytes())
            .unwrap();
        assert_eq!(url, printed);
        assert_eq!(
            browser_url(&url).as_deref(),
            Some("http://localhost:5173/a?host=0.0.0.0#b")
        );
    }

    #[test]
    fn an_over_long_candidate_is_ignored() {
        let prefix = "http://localhost/";
        let at_limit = format!("{prefix}{}", "a".repeat(2048 - prefix.len()));
        let mut scanner = Scanner::default();
        assert_eq!(scanner.feed(at_limit.as_bytes()), None);
        assert_eq!(scanner.feed(b"b\n"), None);
        assert_eq!(
            scanner.feed(b"http://localhost\n").as_deref(),
            Some("http://localhost")
        );
        assert_eq!(
            Scanner::default()
                .feed(format!("{at_limit}\n").as_bytes())
                .as_deref(),
            Some(at_limit.as_str())
        );
    }

    #[test]
    fn a_bare_host_waits_for_the_end_of_the_token() {
        let mut scanner = Scanner::default();
        assert_eq!(scanner.feed(b"http://localhost"), None);
        assert_eq!(scanner.feed(b"@evil.example\n"), None);
        assert_eq!(scanner.feed(b"http://localhost"), None);
        assert_eq!(scanner.finish().as_deref(), Some("http://localhost"));
    }

    #[test]
    fn userinfo_after_every_loopback_host_and_port_is_rejected() {
        for url in [
            "http://localhost:5173@evil.example/",
            "https://127.0.0.1:443@evil.example/",
            "http://[::1]@evil.example/",
            "http://[::1]:8080@evil.example/",
            "http://0.0.0.0@evil.example/",
            "http://0.0.0.0:5173@evil.example/",
            "http://[::1]%40evil.example/",
            "http://LOCALHOST@evil.example/",
            "HTTP://localhost@evil.example/",
            "http://evil.example/http://localhost/",
            "http://evil.example?u=http://localhost/",
            "javascript://localhost/%0aalert(1)",
            "file://localhost/etc/passwd",
        ] {
            assert_eq!(
                Scanner::default().feed(format!("{url}\n").as_bytes()),
                None,
                "{url:?}"
            );
            assert_eq!(browser_url(url), None, "{url:?}");
        }
    }
}
