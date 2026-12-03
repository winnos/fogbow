use std::{collections::BTreeMap, fmt, io};

use serde::Deserialize;
use sha2::{Digest, Sha256};
use ureq::http::Uri;

use crate::{
    HeaderValue, Reason, Request, Response, Transport, TransportError,
    cache::{Cache, CacheEntry},
    npmrc::Npmrc,
    secret::Secret,
};

#[derive(Debug)]
pub enum FetchError {
    Transport(TransportError),
    InvalidUrl,
    TooManyRedirects,
    Unavailable(Reason),
    Status(u16),
    InvalidPackument,
    Cache(io::Error),
}

impl fmt::Display for FetchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Transport(error) => error.fmt(f),
            Self::InvalidUrl => f.write_str("Invalid registry or redirect URL"),
            Self::TooManyRedirects => f.write_str("Registry exceeded five redirects"),
            Self::Unavailable(Reason::NotFound) => f.write_str("Registry package was not found"),
            Self::Unavailable(Reason::Unauthorized) => f.write_str("Registry access was denied"),
            Self::Unavailable(_) => f.write_str("Registry authentication is unavailable"),
            Self::Status(status) => write!(f, "Registry returned HTTP {status}"),
            Self::InvalidPackument => f.write_str("Registry returned invalid package metadata"),
            Self::Cache(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for FetchError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Transport(error) => Some(error),
            Self::Cache(error) => Some(error),
            _ => None,
        }
    }
}

#[derive(Clone, Eq, Hash, PartialEq)]
pub(crate) struct Package {
    pub(crate) registry: String,
    pub(crate) name: String,
}

impl Package {
    pub(crate) fn url(&self) -> Result<Uri, FetchError> {
        let base = parse_url(&self.registry)?;
        if base.query().is_some() || self.registry.contains('#') {
            return Err(FetchError::InvalidUrl);
        }
        parse_url(&format!(
            "{}{}",
            self.registry,
            self.name.replace('/', "%2f")
        ))
    }

    pub(crate) fn blocked(&self, npmrc: &Npmrc) -> Option<Reason> {
        let url = self.url().ok()?;
        let scope = auth_scope(&url)?;
        if npmrc.has_unsupported_auth(&scope) {
            Some(Reason::UnsupportedAuth)
        } else if url.scheme_str() == Some("http") && npmrc.token(&scope).is_some() {
            Some(Reason::InsecureRegistryWithToken)
        } else {
            None
        }
    }

    pub(crate) fn auth_fingerprint(&self, npmrc: &Npmrc) -> Option<[u8; 32]> {
        let url = self.url().ok()?;
        let scope = auth_scope(&url);
        let token = https_token(&url, scope.as_deref(), npmrc)?;
        Some(Sha256::digest(token.as_str()).into())
    }

    pub(crate) fn fetch(
        &self,
        cache: &Cache,
        transport: &dyn Transport,
        npmrc: &Npmrc,
        cached: Option<CacheEntry>,
    ) -> Result<(), FetchError> {
        let initial_url = self.url()?;
        let mut url = initial_url.clone();

        let (response, sent_validator) = {
            let mut redirects = 0;
            loop {
                let request_url = url.to_string();
                if npmrc.contains_token(&request_url) {
                    return Err(FetchError::InvalidUrl);
                }
                let scope = auth_scope(&url);
                if scope
                    .as_deref()
                    .is_some_and(|scope| npmrc.has_unsupported_auth(scope))
                {
                    return Err(FetchError::Unavailable(Reason::UnsupportedAuth));
                }
                let mut headers = vec![
                    (
                        "Accept".into(),
                        HeaderValue::new("application/vnd.npm.install-v1+json"),
                    ),
                    ("User-Agent".into(), HeaderValue::new("tempest")),
                ];
                let validator = if url.scheme() == initial_url.scheme()
                    && url.authority() == initial_url.authority()
                {
                    cached
                        .as_ref()
                        .and_then(|entry| entry.etag.as_deref())
                        .filter(|etag| !npmrc.contains_token(etag))
                } else {
                    None
                };
                if let Some(etag) = validator {
                    headers.push(("If-None-Match".into(), HeaderValue::new(etag)));
                }
                if let Some(token) = https_token(&url, scope.as_deref(), npmrc) {
                    headers.push(("Authorization".into(), HeaderValue::bearer(token)));
                }
                let response = transport
                    .get(&Request {
                        url: request_url,
                        headers,
                    })
                    .map_err(|error| FetchError::Transport(redact_error(error, npmrc)))?;
                if !matches!(response.status, 301 | 302 | 303 | 307 | 308) {
                    break (response, validator.is_some());
                }
                if redirects == 5 {
                    return Err(FetchError::TooManyRedirects);
                }
                let location = response
                    .header("location")
                    .filter(|value| !npmrc.contains_token(value))
                    .ok_or(FetchError::InvalidUrl)?;
                url = redirect_url(&url, location)?;
                redirects += 1;
            }
        };
        let now = cache.now();
        let entry = match response.status {
            200 => packument(response, now)?,
            304 if sent_validator => {
                let mut entry = cached.ok_or(FetchError::Status(304))?;
                entry.fetched_at = now;
                entry
            }
            401 | 403 => return Err(FetchError::Unavailable(Reason::Unauthorized)),
            404 => return Err(FetchError::Unavailable(Reason::NotFound)),
            status => return Err(FetchError::Status(status)),
        };
        if entry
            .versions
            .iter()
            .chain(entry.dist_tags.keys())
            .chain(entry.dist_tags.values())
            .chain(entry.etag.iter())
            .any(|value| npmrc.contains_token(value))
        {
            return Err(FetchError::InvalidPackument);
        }
        transport
            .check_enabled()
            .map_err(|error| FetchError::Transport(redact_error(error, npmrc)))?;
        cache
            .write(&self.registry, &self.name, &entry)
            .map_err(FetchError::Cache)
    }
}

#[derive(Deserialize)]
pub(crate) struct Packument {
    versions: BTreeMap<String, serde::de::IgnoredAny>,
    #[serde(rename = "dist-tags")]
    dist_tags: BTreeMap<String, String>,
}

fn packument(
    response: Response,
    fetched_at: std::time::SystemTime,
) -> Result<CacheEntry, FetchError> {
    let metadata: Packument =
        serde_json::from_slice(&response.body).map_err(|_| FetchError::InvalidPackument)?;
    Ok(metadata.entry(fetched_at, response.header("etag").map(str::to_owned)))
}

impl Packument {
    pub(crate) fn entry(
        self,
        fetched_at: std::time::SystemTime,
        etag: Option<String>,
    ) -> CacheEntry {
        CacheEntry {
            fetched_at,
            etag,
            versions: self.versions.into_keys().collect(),
            dist_tags: self.dist_tags,
        }
    }
}

fn redact_error(error: TransportError, npmrc: &Npmrc) -> TransportError {
    let redact = |value: String| {
        if npmrc.contains_token(&value) {
            "[redacted]".into()
        } else {
            value
        }
    };
    match error {
        TransportError::Connect(value) => TransportError::Connect(redact(value)),
        TransportError::Tls(value) => TransportError::Tls(redact(value)),
        TransportError::Io(value) => TransportError::Io(redact(value)),
        other => other,
    }
}

fn parse_url(url: &str) -> Result<Uri, FetchError> {
    let uri: Uri = url.parse().map_err(|_| FetchError::InvalidUrl)?;
    if !matches!(uri.scheme_str(), Some("http" | "https"))
        || !uri
            .authority()
            .is_some_and(|authority| !authority.as_str().contains('@'))
    {
        return Err(FetchError::InvalidUrl);
    }
    Ok(uri)
}

fn https_token<'a>(url: &Uri, scope: Option<&str>, npmrc: &'a Npmrc) -> Option<&'a Secret> {
    if url.scheme_str() != Some("https") {
        return None;
    }
    npmrc.token(scope?)
}

fn auth_scope(url: &Uri) -> Option<String> {
    let path = url.path();
    // Refuse paths a registry might normalize out of the matching token scope.
    let decoded = path
        .to_ascii_lowercase()
        .replace("%2e", ".")
        .replace("%2f", "/");
    if decoded.contains('\\')
        || decoded.contains("%5c")
        || decoded.split('/').any(|part| matches!(part, "." | ".."))
    {
        return None;
    }
    Some(format!("//{}{path}", url.authority()?))
}

fn redirect_url(base: &Uri, location: &str) -> Result<Uri, FetchError> {
    let location = location.split('#').next().unwrap_or_default();
    if location.is_empty() {
        return Ok(base.clone());
    }
    if location.starts_with("//") {
        return parse_url(&format!(
            "{}:{location}",
            base.scheme_str().unwrap_or_default()
        ));
    }
    let first = location.split(['/', '?']).next().unwrap_or_default();
    if first.contains(':') {
        return parse_url(location);
    }

    let (path, query) = location.split_once('?').unwrap_or((location, ""));
    let path = if path.is_empty() {
        base.path().to_owned()
    } else if path.starts_with('/') {
        normalize_path(path)
    } else {
        let parent = base.path().rsplit_once('/').map_or("", |(dir, _)| dir);
        normalize_path(&format!("{parent}/{path}"))
    };
    let mut parts = base.clone().into_parts();
    let path_and_query = if location.contains('?') {
        format!("{path}?{query}")
    } else {
        path
    };
    parts.path_and_query = Some(path_and_query.parse().map_err(|_| FetchError::InvalidUrl)?);
    Uri::from_parts(parts).map_err(|_| FetchError::InvalidUrl)
}

fn normalize_path(path: &str) -> String {
    let mut parts = Vec::new();
    for part in path[1..].split('/') {
        match part {
            "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    if path.ends_with("/.") || path.ends_with("/..") {
        parts.push("");
    }
    format!("/{}", parts.join("/"))
}
