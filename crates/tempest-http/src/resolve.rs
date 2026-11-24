use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    fs::{self, File},
    io::{self, Read},
    ops::Range,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use bytes::Bytes;
use hyper::{
    Method, Version,
    header::{HeaderName, HeaderValue},
};
use tempest_project::TrustStore;
use url::Url;

use crate::{Body, Environments, ParsedRequest, TlsOptions};

pub type Variables = BTreeMap<String, String>;

pub struct ResolveContext<'a> {
    pub project_root: &'a Path,
    pub request_file: &'a Path,
    pub trust: &'a TrustStore,
    pub environment: &'a str,
    pub environments: &'a Environments,
    pub file_variables: &'a Variables,
    pub globals: &'a Variables,
    pub request_variables: &'a Variables,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RedirectPolicy {
    Off,
    Follow { max: usize },
}

#[derive(Clone, Debug)]
pub struct RunOptions {
    pub connect_timeout: Duration,
    pub idle_timeout: Duration,
    pub redirects: RedirectPolicy,
    pub no_log: bool,
}

impl Default for RunOptions {
    fn default() -> Self {
        Self {
            connect_timeout: Duration::from_secs(10),
            idle_timeout: Duration::from_secs(60),
            redirects: RedirectPolicy::Follow { max: 10 },
            no_log: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SensitiveField {
    Url,
    Header(usize),
    Body,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SensitiveSpan {
    pub field: SensitiveField,
    pub range: Range<usize>,
    pub names: Vec<String>,
}

#[derive(Clone)]
pub struct ResolvedRequest {
    pub method: Method,
    pub url: Url,
    pub version: Option<Version>,
    pub headers: Vec<(HeaderName, HeaderValue)>,
    pub body: Bytes,
    pub options: RunOptions,
    pub tls: TlsOptions,
    pub sensitive: Vec<SensitiveSpan>,
}

impl fmt::Debug for ResolvedRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ResolvedRequest")
            .field("method", &self.method)
            .field("version", &self.version)
            .finish_non_exhaustive()
    }
}

#[derive(Debug)]
pub enum ResolveError {
    Unresolved {
        names: Vec<String>,
        private_env: PathBuf,
    },
    InvalidUrl,
    InvalidHeader(HeaderName),
    UntrustedInclude,
    IncludeOutsideProject(PathBuf),
    IncludeTooLarge(PathBuf),
    IncludeIo {
        path: PathBuf,
        source: io::Error,
    },
    BuiltinUnavailable,
}

impl fmt::Display for ResolveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unresolved { names, private_env } => write!(
                f,
                "unresolved variables {} (private environment: {})",
                names.join(", "),
                private_env.display()
            ),
            Self::InvalidUrl => f.write_str("invalid HTTP URL"),
            Self::InvalidHeader(name) => write!(f, "invalid value for header {name}"),
            Self::UntrustedInclude => f.write_str("body includes require a trusted project"),
            Self::IncludeOutsideProject(path) => {
                write!(f, "body include is outside the project: {}", path.display())
            }
            Self::IncludeTooLarge(path) => {
                write!(f, "body include exceeds 64 MiB: {}", path.display())
            }
            Self::IncludeIo { path, source } => {
                write!(f, "body include {}: {source}", path.display())
            }
            Self::BuiltinUnavailable => f.write_str("could not generate a built-in variable"),
        }
    }
}

impl std::error::Error for ResolveError {}

pub fn resolve(
    request: &ParsedRequest,
    context: &ResolveContext<'_>,
) -> Result<ResolvedRequest, ResolveError> {
    let mut resolver = Resolver {
        context,
        unresolved: BTreeSet::new(),
        sensitive: Vec::new(),
    };
    let raw_url = resolver.expand(&request.url, Some(SensitiveField::Url))?;
    let raw_headers = request
        .headers
        .iter()
        .enumerate()
        .map(|(index, (name, value))| {
            resolver
                .expand(value, Some(SensitiveField::Header(index)))
                .map(|value| (name.clone(), value))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let body = match &request.body {
        Body::Empty => PendingBody::Bytes(Bytes::new()),
        Body::Text(text) => {
            PendingBody::Bytes(resolver.expand(text, Some(SensitiveField::Body))?.into())
        }
        Body::Include(path) => PendingBody::Include(resolver.expand(path, None)?),
    };
    if !resolver.unresolved.is_empty() {
        return Err(ResolveError::Unresolved {
            names: resolver.unresolved.into_iter().collect(),
            private_env: context.environments.private_path().to_owned(),
        });
    }
    let url = normalize_url(&raw_url)?;
    map_url_spans(&raw_url, url.as_str(), &mut resolver.sensitive);
    let headers = raw_headers
        .into_iter()
        .map(|(name, value)| {
            HeaderValue::from_bytes(value.as_bytes())
                .map(|value| (name.clone(), value))
                .map_err(|_| ResolveError::InvalidHeader(name))
        })
        .collect::<Result<_, _>>()?;
    let body = match body {
        PendingBody::Bytes(bytes) => bytes,
        PendingBody::Include(path) => include(context, &path)?,
    };
    let defaults = RunOptions::default();
    Ok(ResolvedRequest {
        method: request.method.clone(),
        url,
        version: request.version,
        headers,
        body,
        options: RunOptions {
            connect_timeout: request
                .directives
                .connect_timeout
                .unwrap_or(defaults.connect_timeout),
            idle_timeout: request.directives.timeout.unwrap_or(defaults.idle_timeout),
            redirects: if request.directives.no_redirect {
                RedirectPolicy::Off
            } else {
                defaults.redirects
            },
            no_log: request.directives.no_log,
        },
        tls: context.environments.tls(context.environment),
        sensitive: resolver.sensitive,
    })
}

enum PendingBody {
    Bytes(Bytes),
    Include(String),
}

pub(crate) fn normalize_url(raw: &str) -> Result<Url, ResolveError> {
    let mut url = Url::parse(raw).map_err(|_| ResolveError::InvalidUrl)?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(ResolveError::InvalidUrl);
    }
    url.set_fragment(None);
    Ok(url)
}

// Map percent-encoded bytes (and ASCII host case changes) back to the expanded URL.
// Structural changes such as dot-segment removal can erase the correspondence.
// Mark the entire normalized URL sensitive whenever the mapping is ambiguous.
fn map_url_spans(raw: &str, url: &str, spans: &mut Vec<SensitiveSpan>) {
    let count = spans
        .iter()
        .take_while(|span| span.field == SensitiveField::Url)
        .count();
    if count == 0 || raw == url {
        return;
    }
    let mut boundaries = vec![0];
    let mut rest = url.as_bytes();
    for byte in raw.bytes() {
        match rest {
            [actual, tail @ ..] if byte.eq_ignore_ascii_case(actual) => rest = tail,
            [b'%', high, low, tail @ ..]
                if hex(*high)
                    .zip(hex(*low))
                    .is_some_and(|(hi, lo)| hi * 16 + lo == byte) =>
            {
                rest = tail;
            }
            _ => break,
        }
        boundaries.push(url.len() - rest.len());
    }
    if boundaries.len() == raw.len() + 1 && (rest.is_empty() || rest == b"/") {
        for span in &mut spans[..count] {
            span.range = boundaries[span.range.start]..boundaries[span.range.end];
        }
    } else {
        let names = spans.drain(..count).flat_map(|span| span.names).collect();
        spans.insert(
            0,
            SensitiveSpan {
                field: SensitiveField::Url,
                range: 0..url.len(),
                names,
            },
        );
    }
}

fn hex(byte: u8) -> Option<u8> {
    (byte as char).to_digit(16).map(|value| value as u8)
}

struct Resolver<'a, 'b> {
    context: &'a ResolveContext<'b>,
    unresolved: BTreeSet<String>,
    sensitive: Vec<SensitiveSpan>,
}

impl Resolver<'_, '_> {
    fn expand(
        &mut self,
        mut rest: &str,
        field: Option<SensitiveField>,
    ) -> Result<String, ResolveError> {
        let mut expanded = String::new();
        while let Some((prefix, template)) = rest.split_once("{{") {
            let Some((name, tail)) = template.split_once("}}") else {
                break;
            };
            expanded.push_str(prefix);
            rest = tail;
            let name = name.trim();
            let context = self.context;
            let value = context
                .request_variables
                .get(name)
                .or_else(|| context.globals.get(name))
                .map(|s| (s.as_str(), true))
                .or_else(|| {
                    context
                        .file_variables
                        .get(name)
                        .map(|s| (s.as_str(), false))
                })
                .or_else(|| {
                    context
                        .environments
                        .get(context.environment, name)
                        .map(|env| (env.value, env.private))
                });
            if let Some((value, sensitive)) = value {
                let start = expanded.len();
                expanded.push_str(value);
                if let Some(field) = field.filter(|_| sensitive) {
                    self.sensitive.push(SensitiveSpan {
                        field,
                        range: start..expanded.len(),
                        names: vec![name.to_owned()],
                    });
                }
            } else if let Some(value) = builtin(name)? {
                expanded.push_str(&value);
            } else {
                self.unresolved.insert(name.to_owned());
            }
        }
        expanded.push_str(rest);
        Ok(expanded)
    }
}

fn builtin(name: &str) -> Result<Option<String>, ResolveError> {
    let random = rustls::crypto::ring::default_provider().secure_random;
    let value = match name {
        "$timestamp" => SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| ResolveError::BuiltinUnavailable)?
            .as_secs()
            .to_string(),
        "$randomInt" => {
            let mut bytes = [0; 2];
            random
                .fill(&mut bytes)
                .map_err(|_| ResolveError::BuiltinUnavailable)?;
            (u16::from_ne_bytes(bytes) % 1_000).to_string()
        }
        "$uuid" => {
            let mut bytes = [0; 16];
            random
                .fill(&mut bytes)
                .map_err(|_| ResolveError::BuiltinUnavailable)?;
            bytes[6] = 0x40 | (bytes[6] & 0x0f);
            bytes[8] = 0x80 | (bytes[8] & 0x3f);
            let raw = u128::from_be_bytes(bytes);
            format!(
                "{:08x}-{:04x}-{:04x}-{:04x}-{:012x}",
                raw >> 96,
                (raw >> 80) as u16,
                (raw >> 64) as u16,
                (raw >> 48) as u16,
                raw & 0xffff_ffff_ffff
            )
        }
        _ => return Ok(None),
    };
    Ok(Some(value))
}

fn include(context: &ResolveContext<'_>, relative: &str) -> Result<Bytes, ResolveError> {
    const CAP: u64 = 64 * 1024 * 1024;
    let root = context.project_root;
    if !context.trust.is_trusted(root) {
        return Err(ResolveError::UntrustedInclude);
    }
    let io_error = |path: &Path, source| ResolveError::IncludeIo {
        path: path.to_owned(),
        source,
    };
    let root = root.canonicalize().map_err(|error| io_error(root, error))?;
    let base = context.request_file.parent().unwrap_or(Path::new(""));
    let path = root.join(base).join(relative);
    let path = path
        .canonicalize()
        .map_err(|error| io_error(&path, error))?;
    if !path.starts_with(&root) {
        return Err(ResolveError::IncludeOutsideProject(path));
    }
    let metadata = fs::metadata(&path).map_err(|error| io_error(&path, error))?;
    if !metadata.is_file() {
        return Err(io_error(&path, io::Error::other("expected a regular file")));
    }
    if metadata.len() > CAP {
        return Err(ResolveError::IncludeTooLarge(path));
    }
    let mut bytes = Vec::new();
    File::open(&path)
        .and_then(|file| file.take(CAP + 1).read_to_end(&mut bytes))
        .map_err(|error| io_error(&path, error))?;
    if bytes.len() as u64 > CAP {
        return Err(ResolveError::IncludeTooLarge(path));
    }
    Ok(bytes.into())
}
