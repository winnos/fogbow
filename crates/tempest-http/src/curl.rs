use std::{fmt, ops::Range};

use base64::{Engine, engine::general_purpose::STANDARD};
use hyper::{
    Method,
    header::{self, HeaderName, HeaderValue},
};
use url::Url;

use crate::{
    Body, RedirectPolicy, ResolvedRequest, parse, redact::credential, resolve::normalize_url,
};

#[derive(Debug, PartialEq, Eq)]
pub enum CurlError {
    InvalidShell,
    ExpectedCurl,
    UnsupportedFlag(String),
    MissingValue(String),
    MissingUrl,
    MultipleUrls,
    InvalidUrl,
    InvalidHeader,
    InvalidMethod,
    FileArgument(String),
    UnrepresentableBody,
    BinaryExport,
}

impl fmt::Display for CurlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidShell => f.write_str("invalid shell quoting"),
            Self::ExpectedCurl => f.write_str("expected a curl command"),
            Self::UnsupportedFlag(flag) => write!(f, "unsupported cURL flag {flag}"),
            Self::MissingValue(flag) => write!(f, "missing value for cURL flag {flag}"),
            Self::MissingUrl => f.write_str("cURL command is missing a URL"),
            Self::MultipleUrls => f.write_str("cURL import accepts one URL"),
            Self::InvalidUrl => f.write_str("invalid HTTP URL"),
            Self::InvalidHeader => f.write_str("invalid HTTP header"),
            Self::InvalidMethod => f.write_str("invalid HTTP method"),
            Self::FileArgument(flag) => write!(f, "cURL file argument for {flag} is unsupported"),
            Self::UnrepresentableBody => {
                f.write_str("the cURL body cannot be represented as request-file text")
            }
            Self::BinaryExport => f.write_str("cURL export needs UTF-8 without NUL bytes"),
        }
    }
}

impl std::error::Error for CurlError {}

#[derive(Default)]
struct Import {
    url: Option<Url>,
    method: Option<Method>,
    headers: Vec<(HeaderName, String)>,
    data: Option<String>,
    json: bool,
    get: bool,
    head: bool,
    follow: bool,
    insecure: bool,
    ignored: Vec<&'static str>,
    redactions: Vec<(Range<usize>, String)>,
}

pub fn import_curl(command: &str) -> Result<String, CurlError> {
    let tokens = shell_tokens(command)?;
    let mut tokens = tokens.iter();
    if tokens.next().is_none_or(|token| token.word != "curl") {
        return Err(CurlError::ExpectedCurl);
    }
    let mut import = Import::default();
    while let Some(token) = tokens.next() {
        if !token.word.starts_with('-') {
            import.set_url(&token.word)?;
            continue;
        }
        let (flag, attached, prefix) = option(&token.word);
        match flag {
            "-G" | "--get" if attached.is_none() => import.get = true,
            "-I" | "--head" if attached.is_none() => import.head = true,
            "-L" | "--location" if attached.is_none() => import.follow = true,
            "-k" | "--insecure" if attached.is_none() => import.insecure = true,
            "-s" | "--silent" if attached.is_none() => import.ignored.push("-s"),
            "-S" | "--show-error" if attached.is_none() => import.ignored.push("-S"),
            "-sS" | "-Ss" => import.ignored.extend(["-s", "-S"]),
            "-v" | "--verbose" if attached.is_none() => import.ignored.push("-v"),
            "-i" | "--include" if attached.is_none() => import.ignored.push("-i"),
            "--compressed" if attached.is_none() => import.ignored.push("--compressed"),
            "-X" | "--request" | "-H" | "--header" | "--url" | "-d" | "--data" | "--data-raw"
            | "--data-binary" | "--data-ascii" | "--json" | "-u" | "--user" | "-A"
            | "--user-agent" | "-e" | "--referer" | "-b" | "--cookie" => {
                let (value, span) = if let Some(value) = attached {
                    (value, token.span.clone())
                } else {
                    let value = tokens
                        .next()
                        .ok_or_else(|| CurlError::MissingValue(flag.to_owned()))?;
                    (value.word.as_str(), value.span.clone())
                };
                if let Some(masked) = import.argument(flag, value)? {
                    import
                        .redactions
                        .push((span, format!("{prefix}{}", quote(&masked))));
                }
            }
            _ => return Err(CurlError::UnsupportedFlag(flag.to_owned())),
        }
    }
    import.render(command)
}

impl Import {
    fn set_url(&mut self, value: &str) -> Result<(), CurlError> {
        if self.url.is_some() {
            return Err(CurlError::MultipleUrls);
        }
        self.url = Some(normalize_url(value).map_err(|_| CurlError::InvalidUrl)?);
        Ok(())
    }

    fn argument(&mut self, flag: &str, value: &str) -> Result<Option<String>, CurlError> {
        let mut masked = None;
        match flag {
            "-X" | "--request" => {
                self.method = Some(
                    Method::from_bytes(value.as_bytes()).map_err(|_| CurlError::InvalidMethod)?,
                );
            }
            "-H" | "--header" => {
                if value.starts_with('@') {
                    return Err(CurlError::FileArgument(flag.to_owned()));
                }
                let (name, value) = value.split_once(':').ok_or(CurlError::InvalidHeader)?;
                let key = HeaderName::from_bytes(name.trim().as_bytes())
                    .map_err(|_| CurlError::InvalidHeader)?;
                if credential(&key) {
                    masked = Some(format!("{}: <redacted>", name.trim()));
                }
                self.header(key, value.trim())?;
            }
            "--url" => self.set_url(value)?,
            "-u" | "--user" => {
                let credential = if value.contains(':') {
                    value.to_owned()
                } else {
                    format!("{value}:")
                };
                self.header(
                    header::AUTHORIZATION,
                    &format!("Basic {}", STANDARD.encode(credential)),
                )?;
                masked = Some("<redacted>".to_owned());
            }
            "-A" | "--user-agent" => self.header(header::USER_AGENT, value)?,
            "-e" | "--referer" => self.header(header::REFERER, value)?,
            "-b" | "--cookie" => {
                if !value.is_empty() && !value.contains('=') {
                    return Err(CurlError::FileArgument(flag.to_owned()));
                }
                self.header(header::COOKIE, value)?;
                masked = Some("<redacted>".to_owned());
            }
            _ => {
                if flag != "--data-raw" && value.starts_with('@') {
                    return Err(CurlError::FileArgument(flag.to_owned()));
                }
                if flag == "--json" {
                    self.json = true;
                }
                let data = self.data.get_or_insert_with(String::new);
                if flag != "--json" && !data.is_empty() {
                    data.push('&');
                }
                data.push_str(value);
            }
        }
        Ok(masked)
    }

    fn header(&mut self, name: HeaderName, value: &str) -> Result<(), CurlError> {
        HeaderValue::from_bytes(value.as_bytes()).map_err(|_| CurlError::InvalidHeader)?;
        self.headers.push((name, value.to_owned()));
        Ok(())
    }

    fn default_header(&mut self, name: HeaderName, value: &str) {
        if !self.headers.iter().any(|(key, _)| *key == name) {
            self.headers.push((name, value.to_owned()));
        }
    }

    fn render(mut self, command: &str) -> Result<String, CurlError> {
        if self.json {
            self.default_header(header::CONTENT_TYPE, "application/json");
            self.default_header(header::ACCEPT, "application/json");
        } else if self.data.is_some() && !self.get {
            self.default_header(header::CONTENT_TYPE, "application/x-www-form-urlencoded");
        }
        let mut url = self.url.ok_or(CurlError::MissingUrl)?;
        let has_data = self.data.is_some();
        let mut data = self.data.unwrap_or_default();
        if self.get && !data.is_empty() {
            let query = url
                .query()
                .filter(|q| !q.is_empty())
                .map_or_else(|| data.clone(), |q| format!("{q}&{data}"));
            url.set_query(Some(&query));
            data.clear();
        }
        let method = self.method.unwrap_or({
            if self.head {
                Method::HEAD
            } else if self.get || !has_data {
                Method::GET
            } else {
                Method::POST
            }
        });
        let mut redacted = String::new();
        let mut cursor = 0;
        for (span, replacement) in self.redactions {
            redacted.push_str(&command[cursor..span.start]);
            redacted.push_str(&replacement);
            cursor = span.end;
        }
        redacted.push_str(&command[cursor..]);
        let mut text = String::new();
        for line in redacted.lines() {
            text.push_str("# ");
            text.push_str(line);
            text.push('\n');
        }
        if !self.follow {
            text.push_str("# @no-redirect\n");
        }
        if self.insecure {
            text.push_str(
                "# TLS verification is controlled by $tls.verify in http-env.private.json.\n",
            );
        }
        if !self.ignored.is_empty() {
            text.push_str(&format!(
                "# Ignored cURL flags {}\n",
                self.ignored.join(", ")
            ));
        }
        text.push_str(&format!("{method} {url}\n"));
        for (name, value) in &self.headers {
            text.push_str(&format!("{name}: {value}\n"));
        }
        if !data.is_empty() {
            text.push('\n');
            text.push_str(&data);
        }
        let file = parse(&text);
        let [parsed] = file.requests.as_slice() else {
            return Err(CurlError::UnrepresentableBody);
        };
        let parsed = parsed.request.as_ref().map_err(|error| match error {
            crate::ParseError::UnknownMethod(_) => CurlError::InvalidMethod,
            _ => CurlError::UnrepresentableBody,
        })?;
        if parsed.pre_request.is_some()
            || parsed.response_handler.is_some()
            || parsed.body
                != if data.is_empty() {
                    Body::Empty
                } else {
                    Body::Text(data)
                }
        {
            return Err(CurlError::UnrepresentableBody);
        }
        Ok(text)
    }
}

pub fn export_curl(request: &ResolvedRequest) -> Result<String, CurlError> {
    let method = request.method.as_str();
    let method = if method
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    {
        method.to_owned()
    } else {
        quote(method)
    };
    let mut command = format!("curl -X {method} {}", quote(request.url.as_str()));
    for (name, value) in &request.headers {
        let value = shell_text(value.as_bytes())?;
        command.push_str(" -H ");
        command.push_str(&quote(&format!("{name}: {value}")));
    }
    if !request.body.is_empty() {
        command.push_str(" --data-raw ");
        command.push_str(&quote(shell_text(&request.body)?));
    }
    if matches!(request.options.redirects, RedirectPolicy::Follow { .. }) {
        command.push_str(" -L");
    }
    Ok(command)
}

fn shell_text(bytes: &[u8]) -> Result<&str, CurlError> {
    if bytes.contains(&0) {
        return Err(CurlError::BinaryExport);
    }
    std::str::from_utf8(bytes).map_err(|_| CurlError::BinaryExport)
}

fn quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

fn option(word: &str) -> (&str, Option<&str>, &str) {
    if word.starts_with("--") {
        if let Some((flag, value)) = word.split_once('=') {
            return (flag, Some(value), &word[..flag.len() + 1]);
        }
    } else if let Some(flag) = word
        .get(..2)
        .filter(|flag| matches!(*flag, "-X" | "-H" | "-d" | "-u" | "-A" | "-e" | "-b"))
        && word.len() > 2
    {
        return (flag, Some(&word[2..]), flag);
    }
    (word, None, "")
}

struct Token {
    word: String,
    span: Range<usize>,
}

// shlex decodes the words. Keep each word's original span so only the
// credential arguments need to be rewritten for the command comment.
fn shell_tokens(command: &str) -> Result<Vec<Token>, CurlError> {
    let bytes = command.as_bytes();
    if bytes.contains(&0) {
        return Err(CurlError::InvalidShell);
    }
    let mut tokens = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        if let Some(width) = continuation(&bytes[at..]) {
            at += width;
            continue;
        }
        if delimiter(bytes[at]) {
            at += 1;
            continue;
        }
        if bytes[at] == b'#' {
            at += bytes[at..]
                .iter()
                .position(|&b| b == b'\n')
                .unwrap_or(bytes.len() - at);
            continue;
        }
        let start = at;
        let mut quote = None;
        let mut word = Vec::new();
        while let Some(&byte) = bytes.get(at) {
            if quote.is_none() && delimiter(byte) {
                break;
            }
            if byte == b'\\' && quote != Some(b'\'') {
                if let Some(width) = continuation(&bytes[at..]) {
                    at += width;
                    continue;
                }
                let end = (at + 2).min(bytes.len());
                word.extend_from_slice(&bytes[at..end]);
                at = end;
                continue;
            }
            if quote == Some(byte) {
                quote = None;
            } else if quote.is_none() && matches!(byte, b'\'' | b'"') {
                quote = Some(byte);
            }
            word.push(byte);
            at += 1;
        }
        let decoded = shlex::bytes::split(&word).ok_or(CurlError::InvalidShell)?;
        let [word] = <[_; 1]>::try_from(decoded).map_err(|_| CurlError::InvalidShell)?;
        let word = String::from_utf8(word).map_err(|_| CurlError::InvalidShell)?;
        tokens.push(Token {
            word,
            span: start..at,
        });
    }
    Ok(tokens)
}

fn delimiter(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | b'\r')
}

fn continuation(bytes: &[u8]) -> Option<usize> {
    if bytes.starts_with(b"\\\r\n") {
        Some(3)
    } else if bytes.starts_with(b"\\\n") {
        Some(2)
    } else {
        None
    }
}
