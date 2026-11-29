//! Detect Node inspector banners in terminal output.

use std::{net::IpAddr, str};

const MAX_LINE_BYTES: usize = 2048;
const BANNER_PREFIX: &[u8] = b"Debugger listening on ws://";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct InspectorOffer {
    pub(crate) host: String,
    pub(crate) port: u16,
}

impl InspectorOffer {
    pub(crate) fn endpoint(&self) -> (&str, u16) {
        (&self.host, self.port)
    }

    pub(crate) fn address(&self) -> String {
        let (host, port) = self.endpoint();
        if host.contains(':') {
            format!("[{host}]:{port}")
        } else {
            format!("{host}:{port}")
        }
    }
}

#[derive(Clone, Copy, Default)]
enum Escape {
    #[default]
    Text,
    Start,
    Csi,
    Osc,
    OscEnd,
}

#[derive(Default)]
pub(crate) struct Matcher {
    line: Vec<u8>,
    escape: Escape,
    discarded: bool,
}

impl Matcher {
    pub(crate) fn feed(&mut self, bytes: &[u8]) -> Option<InspectorOffer> {
        let mut latest = None;
        for &byte in bytes {
            use Escape::*;
            self.escape = match (self.escape, byte) {
                (Start, b'[') => Csi,
                (Start, b']') => Osc,
                (Csi, 0x20..=0x3f) => Csi,
                (Csi, 0x40..=0x7e) => Text,
                (Osc | OscEnd, 0x07) | (OscEnd, b'\\') => Text,
                (Osc | OscEnd, 0x1b) => OscEnd,
                (Osc | OscEnd, _) => Osc,
                (_, 0x1b) => Start,
                (escape, _) => {
                    self.discarded |= !matches!(escape, Text);
                    if matches!(byte, b'\r' | b'\n') {
                        if !self.discarded
                            && let Some(offer) = parse_banner(&self.line)
                        {
                            latest = Some(offer);
                        }
                        self.line.clear();
                        self.discarded = false;
                    } else if self.line.len() == MAX_LINE_BYTES {
                        self.discarded = true;
                    } else if !self.discarded {
                        self.line.push(byte);
                    }
                    Text
                }
            };
        }
        latest
    }
}

fn parse_banner(line: &[u8]) -> Option<InspectorOffer> {
    let (authority, _) = str::from_utf8(line.strip_prefix(BANNER_PREFIX)?)
        .ok()?
        .split_once('/')?;
    // The typed parser also accepts a bare port. A banner must name its host.
    if authority.starts_with(':') || !authority.contains(':') || authority.trim() != authority {
        return None;
    }
    let (host, port) = tempest_dap::parse_target(authority)?;
    let address: IpAddr = host.parse().ok()?;
    if !address.is_loopback() && !address.is_unspecified() {
        return None;
    }
    Some(InspectorOffer {
        host: tempest_dap::normalise_host(&address.to_string()),
        port,
    })
}

#[cfg(test)]
mod tests {
    use super::{InspectorOffer, MAX_LINE_BYTES, Matcher};

    const BANNER: &[u8] = b"Debugger listening on ws://127.0.0.1:9229/inspector\r\n";

    fn offer(host: &str, port: u16) -> Option<InspectorOffer> {
        Some(InspectorOffer {
            host: host.to_owned(),
            port,
        })
    }

    #[test]
    fn a_banner_in_one_chunk_yields_its_host_and_port() {
        assert_eq!(Matcher::default().feed(BANNER), offer("127.0.0.1", 9229));
    }

    #[test]
    fn a_banner_split_at_every_byte_boundary_still_matches() {
        for split in 0..BANNER.len() {
            let mut matcher = Matcher::default();
            let first = matcher.feed(&BANNER[..split]);
            let second = matcher.feed(&BANNER[split..]);
            assert_eq!(second.or(first), offer("127.0.0.1", 9229), "{split}");
        }
        let mut matcher = Matcher::default();
        assert_eq!(
            BANNER
                .iter()
                .filter_map(|byte| matcher.feed(&[*byte]))
                .last(),
            offer("127.0.0.1", 9229)
        );
    }

    #[test]
    fn escapes_inside_the_banner_are_skipped() {
        let mut matcher = Matcher::default();
        assert_eq!(matcher.feed(b"Debugger lis\x1b[3"), None);
        assert_eq!(
            matcher.feed(b"6mtening on ws://local\x1b]0;ignore\x1b"),
            None
        );
        assert_eq!(
            matcher.feed(b"\\host:\x1b]0;ignore\x079229/path\x1b[0m\n"),
            offer("127.0.0.1", 9229)
        );
    }

    #[test]
    fn a_wildcard_host_becomes_loopback() {
        let mut matcher = Matcher::default();
        assert_eq!(
            matcher.feed(b"Debugger listening on ws://0.0.0.0:9333/path\n"),
            offer("127.0.0.1", 9333)
        );
        assert_eq!(
            matcher.feed(b"Debugger listening on ws://[::]:9334/path\n"),
            offer("::1", 9334)
        );
    }

    #[test]
    fn an_ipv6_host_is_unbracketed() {
        assert_eq!(
            Matcher::default().feed(b"Debugger listening on ws://[::1]:9229/path\n"),
            offer("::1", 9229)
        );
    }

    #[test]
    fn a_second_banner_replaces_the_first() {
        let next = b"Debugger listening on ws://127.1.2.3:9333/path\n";
        let mut matcher = Matcher::default();
        assert_eq!(matcher.feed(BANNER), offer("127.0.0.1", 9229));
        assert_eq!(matcher.feed(next), offer("127.1.2.3", 9333));
        assert_eq!(
            matcher.feed(&[BANNER, next, b"ordinary output\n"].concat()),
            offer("127.1.2.3", 9333)
        );
    }

    #[test]
    fn text_that_only_resembles_the_banner_yields_nothing() {
        for line in [
            "example: Debugger listening on ws://127.0.0.1:9229/path",
            "Debugger listening on http://127.0.0.1:9229/path",
            "Debugger listening on ws://127.0.0.1:9229",
            "Debugger listening on ws://127.0.0.1:0/path",
            "Debugger listening on ws://127.0.0.1:65536/path",
            "Debugger listening on ws://:9229/path",
        ] {
            assert_eq!(
                Matcher::default().feed(format!("{line}\n").as_bytes()),
                None,
                "{line}"
            );
        }
    }

    #[test]
    fn an_overlong_line_is_discarded_without_growth() {
        let mut matcher = Matcher::default();
        assert_eq!(matcher.feed(&BANNER[..BANNER.len() - 2]), None);
        assert_eq!(matcher.feed(&vec![b'x'; MAX_LINE_BYTES * 2]), None);
        assert!(matcher.line.capacity() <= MAX_LINE_BYTES);
        assert_eq!(matcher.feed(BANNER), None);
        assert_eq!(matcher.feed(BANNER), offer("127.0.0.1", 9229));
    }

    #[test]
    fn a_remote_host_banner_yields_no_offer() {
        for host in [
            "example.invalid",
            "192.168.1.10",
            "[2001:db8::1]",
            "localhost.example.invalid",
            "localhost@evil.example",
            "localhost\\@evil.example",
            "127.0.0.1:9229@evil.example",
        ] {
            let line = format!("Debugger listening on ws://{host}:9229/path\n");
            assert_eq!(Matcher::default().feed(line.as_bytes()), None, "{host}");
        }
    }
}
