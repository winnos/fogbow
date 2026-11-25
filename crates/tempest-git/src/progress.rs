use std::sync::{Arc, Mutex};

use tempest_process::Killer;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Progress {
    Phase {
        remote: String,
        phase: String,
        current: u64,
        total: Option<u64>,
        done: bool,
    },
    Message {
        remote: String,
        text: String,
    },
}

/// A shared cancellation signal for Git sync commands.
#[derive(Clone, Default)]
pub struct Cancel(Arc<Mutex<CancelState>>);

#[derive(Default)]
struct CancelState {
    cancelled: bool,
    running: Vec<Arc<Killer>>,
}

impl Cancel {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        let mut state = self.0.lock().unwrap();
        state.cancelled = true;
        for killer in &state.running {
            killer.kill();
        }
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.lock().unwrap().cancelled
    }

    pub(crate) fn register(&self, killer: Killer) -> Registration<'_> {
        let killer = Arc::new(killer);
        let mut state = self.0.lock().unwrap();
        // Cancellation can land between the caller's pre-spawn check and here.
        if state.cancelled {
            killer.kill();
        }
        state.running.push(Arc::clone(&killer));
        Registration {
            cancel: self,
            killer,
        }
    }
}

pub(crate) struct Registration<'a> {
    cancel: &'a Cancel,
    killer: Arc<Killer>,
}

impl Drop for Registration<'_> {
    fn drop(&mut self) {
        let mut state = self.cancel.0.lock().unwrap();
        state
            .running
            .retain(|killer| !Arc::ptr_eq(killer, &self.killer));
    }
}

const LINE_BYTES: usize = 8 * 1024;

pub(crate) fn redact(text: &str) -> String {
    let mut redacted = String::with_capacity(text.len());
    for line in text.split_inclusive(['\r', '\n']) {
        let mut field = line.trim_start();
        while let Some((prefix, body)) = field.split_once(": ")
            && matches!(
                prefix,
                "remote" | "fatal" | "error" | "warning" | "credential"
            )
        {
            field = body.trim_start();
        }
        if let Some((key, value)) = field.split_once('=')
            && matches!(
                key,
                "username"
                    | "password"
                    | "password_expiry_utc"
                    | "oauth_refresh_token"
                    | "access_token"
                    | "refresh_token"
                    | "credential"
                    | "state[]"
            )
        {
            redacted.push_str(&line[..line.len() - value.len()]);
            redacted.push_str("***");
            redacted.push_str(&value[value.trim_end_matches(['\r', '\n']).len()..]);
        } else {
            redact_url_userinfo(line, &mut redacted);
        }
    }
    redacted
}

fn redact_url_userinfo(line: &str, redacted: &mut String) {
    let mut rest = line;
    while let Some(colon) = rest.find("://") {
        let (prefix, url) = rest.split_at(colon + 3);
        redacted.push_str(prefix);
        let scheme = rest[..colon]
            .rsplit(|c: char| !(c.is_ascii_alphanumeric() || "+.-".contains(c)))
            .next()
            .unwrap_or_default();
        // The scheme can start within this run when punctuation such as an
        // ellipsis is attached to the front of a URL in a diagnostic.
        if scheme.contains(|c: char| c.is_ascii_alphabetic()) {
            // A malformed URL may contain a raw '?' or '#' in its password.
            let end = url
                .find(|c: char| c.is_whitespace() || "/\"'".contains(c))
                .unwrap_or(url.len());
            if let Some(at) = url[..end].rfind('@') {
                redacted.push_str("***@");
                rest = &url[at + 1..];
                continue;
            }
        }
        rest = url;
    }
    redacted.push_str(rest);
}

#[derive(Default)]
pub(crate) struct Lines {
    pending: Vec<u8>,
    truncated: bool,
}

impl Lines {
    pub(crate) fn push(&mut self, chunk: &[u8], emit: &mut dyn FnMut(&str)) {
        let mut parts = chunk
            .split(|&byte| matches!(byte, b'\r' | b'\n'))
            .peekable();
        while let Some(part) = parts.next() {
            let keep = part.len().min(LINE_BYTES - self.pending.len());
            self.pending.extend_from_slice(&part[..keep]);
            self.truncated |= keep < part.len();
            if parts.peek().is_some() {
                self.finish(emit);
            }
        }
    }

    pub(crate) fn finish(&mut self, emit: &mut dyn FnMut(&str)) {
        let line = String::from_utf8_lossy(&self.pending);
        let line = if self.truncated {
            // The final token may contain userinfo whose terminating @ lies
            // beyond the byte cap. Discard it before redacting complete tokens.
            let end = line.rfind(char::is_whitespace).unwrap_or(0);
            &line[..end]
        } else {
            &line
        };
        if !line.trim_end().is_empty() {
            emit(&redact(line.trim_end()));
        }
        self.pending.clear();
        self.truncated = false;
    }
}

pub(crate) fn parse(remote: &str, redacted_line: &str) -> Option<Progress> {
    if redacted_line.trim().is_empty() {
        return None;
    }
    let line = redacted_line
        .strip_prefix("remote: ")
        .unwrap_or(redacted_line);
    let done = line.ends_with(", done.");
    if let Some((phase, counts)) = line.split_once(": ")
        && let Some((current, total)) = phase_counts(counts.trim_start())
    {
        return Some(Progress::Phase {
            remote: remote.into(),
            phase: phase.into(),
            current,
            total,
            done,
        });
    }
    Some(Progress::Message {
        remote: remote.into(),
        text: redacted_line.into(),
    })
}

fn phase_counts(counts: &str) -> Option<(u64, Option<u64>)> {
    if let Some((percent, counts)) = counts.split_once('%') {
        percent.parse::<u64>().ok()?;
        let (counts, _) = counts.trim_start().strip_prefix('(')?.split_once(')')?;
        let (current, total) = counts.split_once('/')?;
        return Some((current.parse().ok()?, Some(total.parse().ok()?)));
    }
    Some((counts.strip_suffix(", done.")?.parse().ok()?, None))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn events(stderr: &[u8], size: usize) -> Vec<Progress> {
        let mut lines = Lines::default();
        let mut events = Vec::new();
        let mut emit = |line: &str| events.extend(parse("origin", line));
        for chunk in stderr.chunks(size) {
            lines.push(chunk, &mut emit);
        }
        lines.finish(&mut emit);
        events
    }

    fn phase(phase: &str, current: u64, total: Option<u64>, done: bool) -> Progress {
        Progress::Phase {
            remote: "origin".into(),
            phase: phase.into(),
            current,
            total,
            done,
        }
    }

    fn message(text: &str) -> Progress {
        Progress::Message {
            remote: "origin".into(),
            text: text.into(),
        }
    }

    #[test]
    fn parses_captured_fetch_and_push_at_any_chunk_size() {
        // Excerpts from Git 2.50.0 against a file:// bare remote.
        let fetch = b"remote: Enumerating objects: 8, done.        \n\
            remote: Counting objects:  12% (1/8)        \r\
            remote: Counting objects: 100% (8/8), done.        \n\
            remote: Total 8 (delta 0), reused 0 (delta 0), pack-reused 0 (from 0)        \n\
            From file:///fixture/bare\n";
        let push = b"Enumerating objects: 8, done.\n\
            Counting objects:  12% (1/8)\r\
            Writing objects: 100% (8/8), 445 bytes | 445.00 KiB/s, done.\n\
            To file:///fixture/bare\n";
        for size in [1, 7, usize::MAX] {
            assert_eq!(
                events(fetch, size),
                [
                    phase("Enumerating objects", 8, None, true),
                    phase("Counting objects", 1, Some(8), false),
                    phase("Counting objects", 8, Some(8), true),
                    message(
                        "remote: Total 8 (delta 0), reused 0 (delta 0), pack-reused 0 (from 0)"
                    ),
                    message("From file:///fixture/bare"),
                ]
            );
            assert_eq!(
                events(push, size),
                [
                    phase("Enumerating objects", 8, None, true),
                    phase("Counting objects", 1, Some(8), false),
                    phase("Writing objects", 8, Some(8), true),
                    message("To file:///fixture/bare"),
                ]
            );
        }
    }

    #[test]
    fn decodes_multibyte_and_invalid_input_and_flushes_a_partial_line() {
        assert_eq!(
            events(b"caf\xc3\xa9\r\n\r\nbad \xff", 1),
            [message("café"), message("bad �")]
        );
        assert_eq!(parse("origin", " "), None);
    }

    #[test]
    fn redacts_credentials_from_every_url_authority() {
        for (input, expected) in [
            ("https://user:pass@h/r", "https://***@h/r"),
            ("ssh://token@h/r", "ssh://***@h/r"),
            ("tempesttest://user:SECRET@h/r", "tempesttest://***@h/r"),
            ("https://u:p@ss@h/r", "https://***@h/r"),
            (
                "'git+ssh://user@h/r' git@host:path",
                "'git+ssh://***@h/r' git@host:path",
            ),
            ("https://h/a@b", "https://h/a@b"),
            ("https://one@h 'ssh://two@h'", "https://***@h 'ssh://***@h'"),
        ] {
            assert_eq!(redact(input), expected);
        }
    }

    #[test]
    fn regression_redacts_userinfo_with_raw_query_or_fragment_delimiters() {
        let urls = [
            "https://u:pa?ss@h/r",
            "https://u:pa#ss@h/r",
            "https://u:pa?ss@h?query=value#fragment",
            "https://u:pa#ss@h/r?query=@b#fragment",
            "https://h?query=value#fragment",
        ];
        assert_eq!(
            urls.map(redact),
            [
                "https://***@h/r",
                "https://***@h/r",
                "https://***@h?query=value#fragment",
                "https://***@h/r?query=@b#fragment",
                "https://h?query=value#fragment",
            ]
        );
    }

    #[test]
    fn discards_the_partial_url_and_rest_of_an_overlong_line() {
        let prefix = format!("remote: {}", "x".repeat(LINE_BYTES - 25));
        let stderr = format!("{prefix} https://user:SECRET@host/path\rremote: next\n");
        assert!(stderr.as_bytes()[..LINE_BYTES].ends_with(b"SEC"));
        for size in [1, 7, usize::MAX] {
            assert_eq!(
                events(stderr.as_bytes(), size),
                [message(&prefix), message("remote: next")]
            );
        }
    }
}
