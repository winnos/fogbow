use std::{collections::BTreeMap, fmt::Write as _};

use aho_corasick::{AhoCorasick, MatchKind};
use hyper::header::{AUTHORIZATION, COOKIE, HeaderName, PROXY_AUTHORIZATION, SET_COOKIE};

use crate::{ResolvedRequest, SensitiveField};

const MAX_VALUES: usize = 1_024;
const MAX_BYTES: usize = 1024 * 1024;

pub(crate) const REDACTED: &str = "<redacted>";

#[derive(Default)]
pub(crate) struct SecretValues {
    values: BTreeMap<String, String>,
    size: usize,
    overflow: bool,
}

impl SecretValues {
    pub(crate) fn insert(&mut self, name: &str, value: &str) {
        self.insert_as(value, || format!("{{{{{name}}}}}"));
    }

    fn insert_as(&mut self, value: &str, replacement: impl FnOnce() -> String) {
        if self.overflow || value.is_empty() || self.values.contains_key(value) {
            return;
        }
        let replacement = replacement();
        self.size = self
            .size
            .saturating_add(value.len())
            .saturating_add(replacement.len());
        if self.size > MAX_BYTES || self.values.len() == MAX_VALUES {
            self.overflow = true;
            self.values.clear();
            return;
        }
        self.values.insert(value.to_owned(), replacement);
    }

    pub(crate) fn extend(&mut self, other: Self) {
        if other.overflow {
            self.overflow = true;
            self.values.clear();
        }
        for (value, replacement) in other.values {
            self.insert_as(&value, || replacement);
        }
    }

    pub(crate) fn credentials(&mut self, name: &HeaderName, raw: &[u8]) {
        if !credential(name) {
            return;
        }
        let Ok(value) = std::str::from_utf8(raw) else {
            return;
        };
        self.insert_as(value, || REDACTED.to_owned());
        if name == AUTHORIZATION || name == PROXY_AUTHORIZATION {
            if let Some((_, token)) = value.split_once(char::is_whitespace) {
                self.insert_as(token.trim(), || REDACTED.to_owned());
            }
        } else {
            let mut fields = value.split(';');
            let pairs: &mut dyn Iterator<Item = &str> = if name == SET_COOKIE {
                &mut fields.by_ref().take(1)
            } else {
                &mut fields
            };
            for pair in pairs {
                if let Some((_, tail)) = pair.split_once('=') {
                    self.insert_as(tail.trim().trim_matches('"'), || REDACTED.to_owned());
                }
            }
        }
    }

    pub(crate) fn finish(self) -> Redactor {
        if self.overflow {
            return Redactor::All;
        }
        if self.values.is_empty() {
            return Redactor::Plain;
        }
        let mut patterns = self.values.clone();
        for (value, replacement) in self.values {
            let percent = encoded(&value);
            let plus = percent.replace("%20", "+");
            let form = url::form_urlencoded::byte_serialize(value.as_bytes()).collect();
            for variant in [percent, plus, form, json_escaped(&value)] {
                patterns
                    .entry(variant)
                    .or_insert_with(|| replacement.clone());
            }
        }
        let Ok(matcher) = AhoCorasick::builder()
            .match_kind(MatchKind::LeftmostLongest)
            .build(patterns.keys())
        else {
            return Redactor::All;
        };
        Redactor::Matcher(matcher, patterns.into_values().collect())
    }
}

fn encoded(input: &str) -> String {
    let mut result = String::new();
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            result.push(char::from(byte));
        } else {
            let _ = write!(result, "%{byte:02X}");
        }
    }
    result
}

fn json_escaped(value: &str) -> String {
    let quoted = serde_json::Value::String(value.to_owned()).to_string();
    quoted[1..quoted.len() - 1].to_owned()
}

pub(crate) fn credential(name: &HeaderName) -> bool {
    matches!(
        *name,
        AUTHORIZATION | PROXY_AUTHORIZATION | COOKIE | SET_COOKIE
    )
}

pub(crate) enum Redactor {
    Plain,
    All,
    Matcher(AhoCorasick, Vec<String>),
}

impl Redactor {
    pub(crate) fn text(&self, value: &str) -> String {
        String::from_utf8_lossy(&self.bytes(value.as_bytes(), MAX_BYTES)).into_owned()
    }

    pub(crate) fn bytes(&self, value: &[u8], limit: usize) -> Vec<u8> {
        let mut output = Vec::new();
        self.append(&mut output, value, limit);
        output
    }

    pub(crate) fn request(
        &self,
        request: &ResolvedRequest,
        field: SensitiveField,
        value: &[u8],
        limit: usize,
    ) -> Vec<u8> {
        if matches!(self, Self::All) {
            return self.bytes(value, limit);
        }
        let mut output = Vec::new();
        let mut cursor = 0;
        for span in request.sensitive.iter().filter(|span| span.field == field) {
            if output.len() == limit {
                break;
            }
            if span.range.start < cursor
                || span.range.end > value.len()
                || span.range.end < span.range.start
            {
                return Redactor::All.bytes(value, limit);
            }
            self.append(&mut output, &value[cursor..span.range.start], limit);
            for name in &span.names {
                bounded(&mut output, format!("{{{{{name}}}}}").as_bytes(), limit);
            }
            cursor = span.range.end;
        }
        self.append(&mut output, &value[cursor..], limit);
        output
    }

    fn append(&self, output: &mut Vec<u8>, value: &[u8], limit: usize) {
        if output.len() == limit || value.is_empty() {
            return;
        }
        match self {
            Self::Plain => bounded(output, value, limit),
            Self::All => bounded(output, REDACTED.as_bytes(), limit),
            Self::Matcher(matcher, replacements) => {
                let mut cursor = 0;
                for hit in matcher.find_iter(value) {
                    bounded(output, &value[cursor..hit.start()], limit);
                    if output.len() == limit {
                        return;
                    }
                    bounded(
                        output,
                        replacements[hit.pattern().as_usize()].as_bytes(),
                        limit,
                    );
                    cursor = hit.end();
                }
                bounded(output, &value[cursor..], limit);
            }
        }
    }
}

fn bounded(output: &mut Vec<u8>, value: &[u8], limit: usize) {
    output.extend_from_slice(&value[..value.len().min(limit - output.len())]);
}
