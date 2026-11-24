use std::{collections::BTreeMap, fmt, ops::Range, time::Duration};

use hyper::{Method, Version, header::HeaderName};

#[derive(Debug, Default)]
pub struct RequestFile {
    pub variables: BTreeMap<String, String>,
    pub requests: Vec<RequestEntry>,
}

#[derive(Clone, Debug)]
pub struct RequestEntry {
    pub span: Range<usize>,
    pub request: Result<ParsedRequest, ParseError>,
}

#[derive(Clone, Debug)]
pub struct ParsedRequest {
    pub name: Option<String>,
    pub method: Method,
    pub url: String,
    pub version: Option<Version>,
    pub headers: Vec<(HeaderName, String)>,
    pub body: Body,
    pub directives: Directives,
    pub pre_request: Option<String>,
    pub response_handler: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Body {
    #[default]
    Empty,
    Text(String),
    Include(String),
}

#[derive(Clone, Debug, Default)]
pub struct Directives {
    pub no_log: bool,
    pub no_redirect: bool,
    pub timeout: Option<Duration>,
    pub connect_timeout: Option<Duration>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unsupported {
    ResponseReference,
    OutputRedirection,
    WebSocket,
    GraphQl,
    Grpc,
    Multipart,
    ExternalHandler,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParseError {
    Unsupported(Unsupported),
    InvalidRequestLine,
    UnknownMethod(String),
    InvalidHeader,
    InvalidDirective(String),
    InvalidScript,
    InvalidBody,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}

impl std::error::Error for ParseError {}

pub fn parse(source: &str) -> RequestFile {
    let mut file = RequestFile::default();
    let mut span_start = 0;
    let mut content_start = 0;
    let mut offset = 0;
    let mut name = None;
    for line in source.split_inclusive('\n') {
        if let Some(next_name) = line.trim().strip_prefix("###") {
            parse_entry(source, span_start..offset, content_start, name, &mut file);
            name = nonempty(next_name.trim());
            span_start = offset;
            content_start = offset + line.len();
        }
        offset += line.len();
    }
    parse_entry(
        source,
        span_start..source.len(),
        content_start,
        name,
        &mut file,
    );
    file
}

fn parse_entry(
    source: &str,
    span: Range<usize>,
    start: usize,
    name: Option<String>,
    file: &mut RequestFile,
) {
    let mut lines = source[start..span.end].split_inclusive('\n').peekable();
    let mut name = name;
    let mut directives = Directives::default();
    let mut pre_request = None;
    let next = loop {
        let Some(line) = lines.next().map(str::trim) else {
            return;
        };
        if line.is_empty() {
            continue;
        }
        if let Some(block) = line.strip_prefix("< {%") {
            match script(block, &mut lines) {
                Ok(block) if pre_request.is_none() => pre_request = Some(block),
                _ => break Err(ParseError::InvalidScript),
            }
        } else if let Some(comment) = line.strip_prefix('#').or_else(|| line.strip_prefix("//")) {
            if let Err(error) = directive(comment.trim(), &mut name, &mut directives) {
                break Err(error);
            }
        } else if let Some(variable) = line.strip_prefix('@') {
            if let Some((key, value)) = variable.split_once('=')
                && !key.trim().is_empty()
                && !key.trim().contains(char::is_whitespace)
            {
                file.variables
                    .insert(key.trim().to_owned(), value.trim().to_owned());
            } else if let Err(error) = directive(line, &mut name, &mut directives) {
                break Err(error);
            }
        } else {
            break Ok(line);
        }
    };
    let request = next.and_then(|line| request(line, lines, name, directives, pre_request));
    file.requests.push(RequestEntry { span, request });
}

fn request<'a>(
    line: &str,
    mut lines: std::iter::Peekable<impl Iterator<Item = &'a str>>,
    name: Option<String>,
    directives: Directives,
    pre_request: Option<String>,
) -> Result<ParsedRequest, ParseError> {
    let (method, mut url, version) = request_line(line)?;
    while let Some(query) = lines.next_if(|line| line.trim().starts_with(['?', '&'])) {
        url.push_str(query.trim());
    }
    check_reference(&url)?;
    let mut headers = Vec::new();
    for line in lines.by_ref() {
        let line = line.trim();
        if line.is_empty() {
            break;
        }
        if line.starts_with('>') || line.starts_with("< ") || line.starts_with("<>") {
            return parse_body(
                line,
                lines,
                ParsedRequest {
                    name,
                    method,
                    url,
                    version,
                    headers,
                    body: Body::Empty,
                    directives,
                    pre_request,
                    response_handler: None,
                },
            );
        }
        if line.starts_with('#') || line.starts_with("//") {
            continue;
        }
        let (key, value) = line.split_once(':').ok_or(ParseError::InvalidHeader)?;
        let key =
            HeaderName::from_bytes(key.trim().as_bytes()).map_err(|_| ParseError::InvalidHeader)?;
        let value = value.trim();
        if key == hyper::header::CONTENT_TYPE
            && value.to_ascii_lowercase().starts_with("multipart/")
        {
            return Err(ParseError::Unsupported(Unsupported::Multipart));
        }
        check_reference(value)?;
        headers.push((key, value.to_owned()));
    }
    let parsed = ParsedRequest {
        name,
        method,
        url,
        version,
        headers,
        body: Body::Empty,
        directives,
        pre_request,
        response_handler: None,
    };
    match lines.next() {
        Some(first) => parse_body(first, lines, parsed),
        None => Ok(parsed),
    }
}

fn request_line(line: &str) -> Result<(Method, String, Option<Version>), ParseError> {
    if line.starts_with("<>") {
        return Err(ParseError::Unsupported(Unsupported::ResponseReference));
    }
    if line.starts_with(">>") {
        return Err(ParseError::Unsupported(Unsupported::OutputRedirection));
    }
    if line.starts_with("< ") {
        return Err(ParseError::Unsupported(Unsupported::ExternalHandler));
    }
    let mut parts = line.split_whitespace();
    let first = parts.next().ok_or(ParseError::InvalidRequestLine)?;
    match first.to_ascii_uppercase().as_str() {
        "WS" | "WSS" | "WEBSOCKET" => return Err(ParseError::Unsupported(Unsupported::WebSocket)),
        "GRAPHQL" => return Err(ParseError::Unsupported(Unsupported::GraphQl)),
        "GRPC" => return Err(ParseError::Unsupported(Unsupported::Grpc)),
        _ => {}
    }
    let (method, url) = if looks_like_url(first) {
        (Method::GET, first)
    } else {
        let method = match first {
            "GET" => Method::GET,
            "HEAD" => Method::HEAD,
            "POST" => Method::POST,
            "PUT" => Method::PUT,
            "PATCH" => Method::PATCH,
            "DELETE" => Method::DELETE,
            "OPTIONS" => Method::OPTIONS,
            "TRACE" => Method::TRACE,
            _ => return Err(ParseError::UnknownMethod(first.to_owned())),
        };
        (method, parts.next().ok_or(ParseError::InvalidRequestLine)?)
    };
    if url.starts_with("ws://") || url.starts_with("wss://") {
        return Err(ParseError::Unsupported(Unsupported::WebSocket));
    }
    let version = match parts.next() {
        None => None,
        Some("HTTP/1.1") => Some(Version::HTTP_11),
        Some("HTTP/2") => Some(Version::HTTP_2),
        _ => return Err(ParseError::InvalidRequestLine),
    };
    if parts.next().is_some() {
        return Err(ParseError::InvalidRequestLine);
    }
    Ok((method, url.to_owned(), version))
}

fn looks_like_url(value: &str) -> bool {
    value.contains("://") || value.starts_with("{{")
}

fn parse_body<'a>(
    first: &'a str,
    lines: impl Iterator<Item = &'a str>,
    mut request: ParsedRequest,
) -> Result<ParsedRequest, ParseError> {
    let mut lines = std::iter::once(first).chain(lines);
    let mut text = Vec::new();
    while let Some(line) = lines.next() {
        let trimmed = line.trim();
        if trimmed.starts_with(">>") {
            return Err(ParseError::Unsupported(Unsupported::OutputRedirection));
        }
        if trimmed.starts_with("<>") {
            return Err(ParseError::Unsupported(Unsupported::ResponseReference));
        }
        if let Some(block) = trimmed.strip_prefix("> {%") {
            if request.response_handler.is_some() {
                return Err(ParseError::InvalidScript);
            }
            request.response_handler = Some(script(block, &mut lines)?);
            continue;
        }
        if trimmed.starts_with("> ") {
            return Err(ParseError::Unsupported(Unsupported::ExternalHandler));
        }
        check_reference(line)?;
        if !trimmed.is_empty() && request.response_handler.is_some() {
            return Err(ParseError::InvalidBody);
        }
        text.push(line);
    }
    while text.last().is_some_and(|line| line.trim().is_empty()) {
        text.pop();
    }
    request.body = match text.as_slice() {
        [] => Body::Empty,
        [line] if line.trim_start().starts_with("< ") => {
            Body::Include(line.trim_start()[2..].trim().to_owned())
        }
        _ => {
            let mut text = text.concat();
            if text.ends_with('\n') {
                text.pop();
                if text.ends_with('\r') {
                    text.pop();
                }
            }
            Body::Text(text)
        }
    };
    Ok(request)
}

fn script<'a>(
    first: &'a str,
    lines: &mut impl Iterator<Item = &'a str>,
) -> Result<String, ParseError> {
    let mut body = String::new();
    for line in std::iter::once(first).chain(lines) {
        let line = line
            .strip_suffix('\n')
            .map_or(line, |line| line.strip_suffix('\r').unwrap_or(line));
        if let Some(line) = line.trim_end().strip_suffix("%}") {
            body.push_str(line);
            return Ok(body);
        }
        body.push_str(line);
        body.push('\n');
    }
    Err(ParseError::InvalidScript)
}

fn check_reference(value: &str) -> Result<(), ParseError> {
    for part in value.split("{{").skip(1) {
        if let Some((name, _)) = part.split_once("}}")
            && (name.contains(".response.") || name.contains(".request."))
        {
            return Err(ParseError::Unsupported(Unsupported::ResponseReference));
        }
    }
    Ok(())
}

fn directive(
    line: &str,
    name: &mut Option<String>,
    settings: &mut Directives,
) -> Result<(), ParseError> {
    let (key, value) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
    let value = value.trim();
    match key {
        "@name" if !value.is_empty() => *name = nonempty(value),
        "@no-log" if value.is_empty() => settings.no_log = true,
        "@no-redirect" if value.is_empty() => settings.no_redirect = true,
        "@timeout" => {
            settings.timeout =
                Some(duration(value).ok_or_else(|| ParseError::InvalidDirective(key.to_owned()))?)
        }
        "@connect-timeout" => {
            settings.connect_timeout =
                Some(duration(value).ok_or_else(|| ParseError::InvalidDirective(key.to_owned()))?)
        }
        "@name" | "@no-log" | "@no-redirect" => {
            return Err(ParseError::InvalidDirective(key.to_owned()));
        }
        _ => {}
    }
    Ok(())
}

fn duration(value: &str) -> Option<Duration> {
    if let Some(value) = value.strip_suffix("ms") {
        Some(Duration::from_millis(value.trim().parse().ok()?))
    } else {
        Some(Duration::from_secs(
            value
                .strip_suffix('s')
                .unwrap_or(value)
                .trim()
                .parse()
                .ok()?,
        ))
    }
}

fn nonempty(value: &str) -> Option<String> {
    (!value.is_empty()).then(|| value.to_owned())
}
