use std::{
    borrow::Cow,
    collections::{HashMap, HashSet, VecDeque},
    fmt::Write as _,
    fs::{File, Metadata},
    io::{self, Read},
    ops::Range,
    path::{Path, PathBuf},
    sync::LazyLock,
    time::SystemTime,
};

use globset::{GlobBuilder, GlobMatcher};

use crate::{
    BundledSchema, Diagnostic, Document, SchemaError, SchemaId, SchemaSet, Severity, bundled,
    bundled_for_uri, canonical_schema_uri,
};
use crate::{
    catalog::SCHEMA_PREFIX,
    schema::{decode_uri_path, is_meta_schema, without_userinfo},
};

/// The effective string value and source range of the document's root `$schema`.
pub fn document_schema_reference<'doc>(
    document: &'doc Document<'_>,
) -> Option<(Cow<'doc, str>, Range<usize>)> {
    let property = document.root()?.get("$schema")?;
    if !property.has_complete_name() {
        return None;
    }
    let node = property.value();
    Some((node.string()?, node.range()))
}

const MAX_LOCAL_SCHEMA_BYTES: u64 = 8 * 1024 * 1024;
const MAX_LOCAL_REFERENCE_FILES: usize = 32;

static CATALOGUE_PATTERNS: LazyLock<Vec<(&'static str, GlobMatcher, &'static BundledSchema)>> =
    LazyLock::new(|| {
        bundled()
            .iter()
            .flat_map(|schema| {
                schema.file_patterns.iter().map(move |pattern| {
                    (
                        *pattern,
                        matcher(pattern).expect("bundled globs are valid"),
                        schema,
                    )
                })
            })
            .collect()
    });

#[derive(Clone, Debug)]
pub struct Mapping {
    pub pattern: String,
    pub schema: String,
}

#[derive(Clone, Debug, Default)]
pub struct Mappings {
    pub project: Vec<Mapping>,
    pub user: Vec<Mapping>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SchemaSource {
    Document,
    ProjectMapping,
    UserMapping,
    Catalogue,
}

#[derive(Debug, Default)]
pub struct Resolved {
    pub schema: Option<SchemaId>,
    pub source: Option<SchemaSource>,
    /// The selected URL or path with any URI userinfo removed.
    pub uri: Option<String>,
    pub diagnostics: Vec<Diagnostic>,
}

fn select_schema(
    path: &Path,
    project_root: &Path,
    document: &Document<'_>,
    mappings: &Mappings,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<(String, SchemaSource, Range<usize>)> {
    let name = path.file_name().map(Path::new);
    let relative = path.strip_prefix(project_root).ok();
    if let Some((uri, range)) = document_schema_reference(document) {
        return Some((uri.into_owned(), SchemaSource::Document, range));
    }
    if let Some(uri) = mapping_target(&mappings.project, name, relative, diagnostics) {
        return Some((uri.to_owned(), SchemaSource::ProjectMapping, 0..0));
    }
    if let Some(uri) = mapping_target(&mappings.user, name, relative, diagnostics) {
        return Some((uri.to_owned(), SchemaSource::UserMapping, 0..0));
    }
    CATALOGUE_PATTERNS
        .iter()
        .find(|(pattern, matcher, _)| matches_path(pattern, matcher, name, relative))
        .map(|(_, _, schema)| (schema.uri.to_owned(), SchemaSource::Catalogue, 0..0))
}

/// Resolves document schemas using the bundle, explicit registrations, and local files.
#[derive(Default)]
pub struct Resolver {
    schemas: SchemaSet,
    bundle_registered: bool,
    local: HashMap<String, LocalSchema>,
    document_schema_root: Option<PathBuf>,
}

impl Resolver {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn schemas(&self) -> &SchemaSet {
        &self.schemas
    }

    /// Limits local file reads selected by a document's `$schema` to this root.
    /// Pass `None` to lift the restriction.
    pub fn restrict_document_schemas(&mut self, root: Option<PathBuf>) {
        self.document_schema_root = root.map(|path| path.canonicalize().unwrap_or(path));
    }

    /// Registers text provided by the caller at its retrieval URI.
    pub fn add_schema(&mut self, uri: &str, text: &str) -> Result<SchemaId, SchemaError> {
        self.register_bundle();
        self.schemas.add(uri, text)
    }

    /// Resolves a document given an absolute path or a path relative to `project_root`.
    pub fn resolve(
        &mut self,
        path: &Path,
        project_root: &Path,
        document: &Document<'_>,
        mappings: &Mappings,
    ) -> Resolved {
        let path = project_root.join(path);
        let mut resolved = Resolved::default();
        let Some((uri, source, range)) = select_schema(
            &path,
            project_root,
            document,
            mappings,
            &mut resolved.diagnostics,
        ) else {
            return resolved;
        };

        self.register_bundle();
        resolved.source = Some(source);
        let canonical = canonical_schema_uri(&uri);
        let uri = canonical.as_ref();
        let display_uri = without_userinfo(uri);
        resolved.schema = if let Some(schema) = bundled_for_uri(uri) {
            self.schemas.lookup(schema.uri)
        } else if uri.starts_with(SCHEMA_PREFIX)
            && let Some(schema) = self.schemas.lookup(uri)
        {
            Some(schema)
        } else if uri.starts_with("http://") || uri.starts_with("https://") {
            let schema = self.schemas.lookup(uri);
            if schema.is_none() && !is_meta_schema(uri) {
                resolved.diagnostics.push(diagnostic(
                    Severity::Info,
                    range,
                    format!("schema not available offline: {display_uri}"),
                ));
            }
            schema
        } else {
            let base = match source {
                SchemaSource::Document => path.parent(),
                SchemaSource::ProjectMapping => Some(project_root),
                SchemaSource::UserMapping | SchemaSource::Catalogue => None,
            };
            let restriction = if source == SchemaSource::Document {
                self.document_schema_root.clone()
            } else {
                None
            };
            let local = local_target(uri, base).and_then(|path| {
                let path = path.canonicalize().map_err(|error| error.to_string())?;
                if let Some(root) = restriction.as_deref() {
                    if !path.starts_with(root) {
                        return Err("schema is outside the allowed project root".into());
                    }
                    self.evict_outside(root);
                }
                let uri = file_uri(&path);
                let schema = self.load_local(&uri, &path)?;
                for blocked in self.load_local_references(schema, &uri, restriction.as_deref()) {
                    resolved.diagnostics.push(diagnostic(
                        Severity::Warning,
                        range.clone(),
                        format!("Schema reference {blocked:?} is outside the allowed project root"),
                    ));
                }
                Ok::<_, String>(schema)
            });
            match local {
                Ok(schema) => Some(schema),
                Err(error) => {
                    resolved.diagnostics.push(diagnostic(
                        Severity::Warning,
                        range,
                        format!("Cannot load schema {display_uri:?}: {error}"),
                    ));
                    None
                }
            }
        };
        resolved.uri = Some(display_uri.into_owned());
        resolved
    }

    /// Selects the document's schema without loading it or registering any references.
    pub fn schema_association(
        path: &Path,
        project_root: &Path,
        document: &Document<'_>,
        mappings: &Mappings,
    ) -> Option<(String, SchemaSource)> {
        let path = project_root.join(path);
        let (uri, source, _) =
            select_schema(&path, project_root, document, mappings, &mut Vec::new())?;
        Some((without_userinfo(&uri).into_owned(), source))
    }

    fn register_bundle(&mut self) {
        if !self.bundle_registered {
            for schema in bundled() {
                self.schemas
                    .add(schema.uri, schema.text)
                    .expect("bundled schema compiles");
            }
            self.bundle_registered = true;
        }
    }

    fn load_local(&mut self, uri: &str, path: &Path) -> Result<SchemaId, String> {
        let schema = self.load_local_cached(uri, path);
        if schema.is_err()
            && self
                .local
                .get(uri)
                .is_some_and(|entry| entry.schema.is_ok())
        {
            self.evict_local(uri);
        }
        schema
    }

    fn evict_local(&mut self, uri: &str) {
        if let Some(old) = self.local.remove(uri).and_then(|entry| entry.schema.ok()) {
            self.schemas.remove_retrieval(uri, old);
        }
    }

    fn evict_outside(&mut self, root: &Path) {
        // A previous resolution may have loaded a schema via a user mapping.
        self.local.retain(|uri, entry| {
            if entry.path.starts_with(root) {
                return true;
            }
            if let Ok(old) = entry.schema {
                self.schemas.remove_retrieval(uri, old);
            }
            false
        });
    }

    fn load_local_cached(&mut self, uri: &str, canonical: &Path) -> Result<SchemaId, String> {
        let metadata = canonical.metadata().map_err(|error| error.to_string())?;
        let stamp = FileStamp::new(&metadata).map_err(|error| error.to_string())?;
        if let Some(cached) = self.local.get(uri)
            && cached.path == canonical
            && cached.stamp == stamp
            && !cached
                .schema
                .as_ref()
                .is_ok_and(|id| self.schemas.schema(*id).is_none())
        {
            return cached.schema.clone();
        }
        let (bytes, stamp) = read_local_schema(canonical).map_err(|error| error.to_string())?;
        let schema = String::from_utf8(bytes)
            .map_err(|error| error.utf8_error().to_string())
            .and_then(|text| self.schemas.add(uri, &text).map_err(|error| error.message));
        let previous = self.local.insert(
            uri.to_owned(),
            LocalSchema {
                path: canonical.to_path_buf(),
                stamp,
                schema: schema.clone(),
            },
        );
        if schema.is_err()
            && let Some(old) = previous.and_then(|entry| entry.schema.ok())
        {
            self.schemas.remove_retrieval(uri, old);
        }
        schema
    }

    fn load_local_references(
        &mut self,
        root: SchemaId,
        root_uri: &str,
        restriction: Option<&Path>,
    ) -> Vec<String> {
        let mut blocked = Vec::new();
        let mut scanned = HashMap::new();
        let mut pending =
            VecDeque::from(self.schemas.newly_compiled_references(root, &mut scanned));
        let mut references = HashSet::new();
        let mut files = HashSet::from([root_uri.to_owned()]);
        while let Some(reference) = pending.pop_front() {
            if !references.insert(reference.clone()) {
                continue;
            }
            let uri = reference
                .split_once('#')
                .map_or(reference.as_str(), |(uri, _)| uri);
            let file_candidate = uri.starts_with("file:/")
                && files.len() <= MAX_LOCAL_REFERENCE_FILES
                && !files.contains(uri);
            let needs_load = file_candidate
                && (self.local.contains_key(uri) || self.schemas.lookup(uri).is_none());
            if file_candidate
                && (restriction.is_some() || needs_load)
                && let Ok(path) = local_target(uri, None)
            {
                files.insert(uri.to_owned());
                let canonical = path.canonicalize();
                if restriction
                    .is_some_and(|root| !canonical.as_deref().unwrap_or(&path).starts_with(root))
                {
                    self.evict_local(uri);
                    blocked.push(without_userinfo(uri).into_owned());
                    continue;
                }
                if needs_load {
                    // Retain the URI the reference named so its fragments still resolve.
                    match canonical {
                        Ok(canonical) => {
                            let _ = self.load_local(uri, &canonical);
                        }
                        Err(_) => self.evict_local(uri),
                    }
                }
            }
            if let Some(target) = self.schemas.lookup(&reference) {
                pending.extend(self.schemas.newly_compiled_references(target, &mut scanned));
            }
        }
        blocked
    }
}

fn matcher(pattern: &str) -> Result<GlobMatcher, globset::Error> {
    GlobBuilder::new(pattern)
        .literal_separator(true)
        .build()
        .map(|glob| glob.compile_matcher())
}

fn matches_path(
    pattern: &str,
    matcher: &GlobMatcher,
    name: Option<&Path>,
    relative: Option<&Path>,
) -> bool {
    let path = if pattern.contains('/') {
        relative
    } else {
        name
    };
    path.is_some_and(|path| matcher.is_match(path))
}

fn mapping_target<'a>(
    mappings: &'a [Mapping],
    name: Option<&Path>,
    relative: Option<&Path>,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<&'a str> {
    let mut selected: Option<&str> = None;
    let mut reported_conflict = false;
    for mapping in mappings {
        let matcher = match matcher(&mapping.pattern) {
            Ok(matcher) => matcher,
            Err(error) => {
                diagnostics.push(diagnostic(Severity::Warning, 0..0, error.to_string()));
                continue;
            }
        };
        if !matches_path(&mapping.pattern, &matcher, name, relative) {
            continue;
        }
        let target = mapping.schema.as_str();
        if let Some(first) = selected {
            if first != target && !reported_conflict {
                diagnostics.push(diagnostic(
                    Severity::Warning,
                    0..0,
                    format!(
                        "Two schema mappings match this file: {:?} and {:?}",
                        without_userinfo(first),
                        without_userinfo(target)
                    ),
                ));
                reported_conflict = true;
            }
        } else {
            selected = Some(target);
        }
    }
    selected
}

fn diagnostic(severity: Severity, range: Range<usize>, message: String) -> Diagnostic {
    Diagnostic {
        range,
        severity,
        message,
        keyword: None,
        schema_path: None,
    }
}

fn local_target(target: &str, base: Option<&Path>) -> Result<PathBuf, String> {
    let path = if let Some(path) = target
        .strip_prefix("file:")
        .filter(|path| path.starts_with('/'))
    {
        let path = path.strip_prefix("//").map_or(path, |authority_and_path| {
            authority_and_path
                .strip_prefix("localhost")
                .filter(|path| path.starts_with('/'))
                .unwrap_or(authority_and_path)
        });
        if !path.starts_with('/') || path.contains(['#', '?']) {
            return Err("expected an absolute local file URI".into());
        }
        PathBuf::from(decode_uri_path(path).ok_or("invalid percent encoding in file URI")?)
    } else {
        PathBuf::from(target)
    };
    if path.is_absolute() {
        return Ok(path);
    }
    base.map(|base| base.join(path))
        .ok_or_else(|| "expected an absolute schema path".into())
}

fn file_uri(path: &Path) -> String {
    let mut uri = String::from("file://");
    for &byte in path.as_os_str().as_encoded_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'-' | b'.' | b'_' | b'~') {
            uri.push(char::from(byte));
        } else {
            write!(uri, "%{byte:02X}").expect("writing to a string is infallible");
        }
    }
    uri
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct FileStamp {
    length: u64,
    modified: SystemTime,
}

impl FileStamp {
    fn new(metadata: &Metadata) -> io::Result<Self> {
        if !metadata.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "schema path is not a regular file",
            ));
        }
        let length = metadata.len();
        if length > MAX_LOCAL_SCHEMA_BYTES {
            return Err(file_too_large());
        }
        Ok(Self {
            length,
            modified: metadata.modified()?,
        })
    }
}

struct LocalSchema {
    path: PathBuf,
    stamp: FileStamp,
    schema: Result<SchemaId, String>,
}

fn read_local_schema(path: &Path) -> io::Result<(Vec<u8>, FileStamp)> {
    let mut options = File::options();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;

        // The path may have changed since the first metadata check.
        options.custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW);
    }
    let file = options.open(path)?;
    let stamp = FileStamp::new(&file.metadata()?)?;
    let mut bytes = Vec::new();
    (&file)
        .take(MAX_LOCAL_SCHEMA_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_LOCAL_SCHEMA_BYTES {
        return Err(file_too_large());
    }
    if FileStamp::new(&file.metadata()?)? != stamp || bytes.len() as u64 != stamp.length {
        return Err(io::Error::other(
            "schema file changed while it was being read",
        ));
    }
    Ok((bytes, stamp))
}

fn file_too_large() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "schema exceeds the 8 MiB size limit",
    )
}
