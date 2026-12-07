pub(crate) mod compile;
mod refs;

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::ops::Range;
use std::sync::{Arc, Mutex};

use crate::syntax::RetainedTree;
use crate::{Mode, Node, Severity, parse};

pub(crate) use compile::{Assertions, InstanceType, Items, Schema};
use compile::{Cache, Context, Dialect, compile_subtree};
pub(crate) use refs::without_userinfo;
use refs::{decode_fragment, resolve, split_fragment};

pub(crate) fn is_meta_schema(uri: &str) -> bool {
    let (base, fragment) = split_fragment(uri);
    matches!(fragment, None | Some("")) && Dialect::from_uri(base).is_some()
}

pub(crate) fn decode_uri_path(path: &str) -> Option<String> {
    decode_fragment(path)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Draft {
    Draft7,
    Draft2020,
}

/// Identifies a schema node in its set. Replacing a document invalidates its
/// previous IDs, even if the replacement has the same structure.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SchemaId {
    document: usize,
    node: usize,
}

#[derive(Debug)]
pub struct SchemaError {
    pub uri: String,
    /// UTF-8 byte offsets into the schema text.
    pub range: Option<Range<usize>>,
    pub message: String,
}

impl fmt::Display for SchemaError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{}: {}",
            without_userinfo(&self.uri),
            self.message
        )
    }
}

impl std::error::Error for SchemaError {}

/// A collection of caller-supplied schemas. Reference resolution only reads
/// from the set.
#[derive(Default)]
pub struct SchemaSet {
    index: Arc<SchemaIndex>,
    next_document: usize,
}

#[derive(Clone, Default)]
struct SchemaIndex {
    by_uri: HashMap<String, usize>,
    documents: BTreeMap<usize, Arc<SchemaDocument>>,
}

struct SchemaDocument {
    uri: String,
    tree: RetainedTree,
    cache: Mutex<Cache>,
}

impl SchemaSet {
    pub fn new() -> Self {
        Self::default()
    }

    /// Keeps current schema IDs and reference targets usable through later updates.
    pub fn snapshot(&self) -> Self {
        Self {
            index: Arc::clone(&self.index),
            next_document: self.next_document,
        }
    }

    /// Parses and compiles a schema. A failed replacement leaves the previous
    /// document and its IDs usable.
    pub fn add(&mut self, uri: &str, text: &str) -> Result<SchemaId, SchemaError> {
        let document = parse(text, Mode::Json);
        if let Some(error) = document
            .diagnostics()
            .iter()
            .find(|error| error.severity == Severity::Error)
        {
            return Err(SchemaError {
                uri: without_userinfo(uri).into_owned(),
                range: Some(error.range.clone()),
                message: error.message.clone(),
            });
        }
        let index = self.next_document;
        let retrieval_uri = resolve("", split_fragment(uri).0);
        let base = Context {
            dialect: Dialect::default(),
            base: Arc::from(retrieval_uri.as_str()),
        };
        let root = document.root().expect("strict parsing requires a root");
        let cache = compile_subtree(uri, index, root, base)?;
        let document = SchemaDocument {
            uri: uri.into(),
            tree: RetainedTree::new(document),
            cache: Mutex::new(cache),
        };
        let schemas = Arc::make_mut(&mut self.index);
        if let Some(previous) = schemas.by_uri.insert(retrieval_uri, index) {
            schemas.documents.remove(&previous);
        }
        schemas.documents.insert(index, Arc::new(document));
        self.next_document += 1;
        Ok(SchemaId {
            document: index,
            node: 0,
        })
    }

    /// Looks up a URI, optionally followed by a JSON Pointer or an anchor.
    /// Arbitrary pointer targets are compiled lazily and cached.
    pub fn lookup(&self, reference: &str) -> Option<SchemaId> {
        let (base, fragment) = split_fragment(reference);
        let base = resolve("", base);
        let fragment = match fragment {
            None | Some("") => String::new(),
            Some(fragment) => decode_fragment(fragment)?,
        };
        if fragment.is_empty() {
            return self.resource(&base);
        }
        if !fragment.starts_with('/') {
            return self.resource(&format!("{base}#{fragment}"));
        }
        let resource = self.resource(&base)?;
        let document = self.document(resource)?;
        let root = document.tree.node(resource.node);
        let node = refs::pointer(&document.tree, root, &fragment)?;
        document.compile_pointer(resource.document, node)
    }

    /// Returns the draft of a live ID from this set.
    ///
    /// # Panics
    ///
    /// Panics when the ID was invalidated by a successful replacement.
    pub fn draft(&self, id: SchemaId) -> Draft {
        self.schema(id).expect("expected a live schema ID").draft
    }

    /// Returns sorted, unique absolute reference targets outside the document.
    pub fn external_refs(&self, uri: &str) -> Vec<String> {
        let Some(id) = self.lookup(uri) else {
            return Vec::new();
        };
        let document = self.document(id).expect("lookup returns live IDs");
        let cache = document.cache.lock().unwrap();
        let retrieval_uri = resolve("", split_fragment(&document.uri).0);
        let mut refs: Vec<_> = cache
            .schemas
            .values()
            .filter_map(|entry| {
                let reference = entry.schema.reference.as_ref()?;
                let (base, fragment) = split_fragment(reference);
                let own_anchor = fragment.and_then(decode_fragment).is_some_and(|anchor| {
                    cache.resources.contains_key(&format!("{base}#{anchor}"))
                });
                (base != retrieval_uri && !cache.resources.contains_key(base) && !own_anchor)
                    .then(|| reference.clone())
            })
            .collect();
        refs.sort_unstable();
        refs.dedup();
        refs
    }

    pub(crate) fn schema(&self, id: SchemaId) -> Option<Arc<Schema>> {
        self.document(id)?
            .cache
            .lock()
            .unwrap()
            .schemas
            .get(&id.node)
            .map(|entry| Arc::clone(&entry.schema))
    }

    pub(crate) fn remove_retrieval(&mut self, uri: &str, id: SchemaId) {
        if self.index.by_uri.get(uri) == Some(&id.document) {
            let schemas = Arc::make_mut(&mut self.index);
            schemas.by_uri.remove(uri);
            schemas.documents.remove(&id.document);
        }
    }

    pub(crate) fn newly_compiled_references(
        &self,
        id: SchemaId,
        scanned: &mut HashMap<SchemaId, usize>,
    ) -> Vec<String> {
        let Some(document) = self.document(id) else {
            return Vec::new();
        };
        let cache = document.cache.lock().unwrap();
        let root = SchemaId {
            document: id.document,
            node: 0,
        };
        let size = cache.schemas.len();
        if scanned.insert(root, size) == Some(size) {
            return Vec::new();
        }
        let mut references: Vec<_> = cache
            .schemas
            .values()
            .filter_map(|entry| entry.schema.reference.clone())
            .collect();
        references.sort_unstable();
        references.dedup();
        references
    }

    pub(crate) fn pointer(&self, id: SchemaId) -> Option<String> {
        let mut node = self.document(id)?.tree.node(id.node);
        let mut segments = Vec::new();
        while let Some(parent) = node.parent() {
            let segment = if parent.kind() == crate::NodeKind::Array {
                parent
                    .items()
                    .position(|item| item.id() == node.id())?
                    .to_string()
            } else {
                parent
                    .properties()
                    .find(|property| property.value().id() == node.id())?
                    .key()
                    .replace('~', "~0")
                    .replace('/', "~1")
            };
            segments.push(segment);
            node = parent;
        }
        let mut pointer = String::new();
        for segment in segments.iter().rev() {
            pointer.push('/');
            pointer.push_str(segment);
        }
        Some(pointer)
    }

    fn document(&self, id: SchemaId) -> Option<&SchemaDocument> {
        self.index.documents.get(&id.document).map(Arc::as_ref)
    }

    fn resource(&self, uri: &str) -> Option<SchemaId> {
        if let Some(&document) = self.index.by_uri.get(uri) {
            return Some(SchemaId { document, node: 0 });
        }
        self.index
            .documents
            .iter()
            .rev()
            .find_map(|(&document, entry)| {
                let cache = entry.cache.lock().unwrap();
                cache
                    .resources
                    .get(uri)
                    .map(|&node| SchemaId { document, node })
            })
    }
}

impl SchemaDocument {
    fn compile_pointer(&self, document: usize, node: Node<'_>) -> Option<SchemaId> {
        let mut cache = self.cache.lock().unwrap();
        if !cache.schemas.contains_key(&node.id()) {
            let mut parent = node.parent();
            let context = loop {
                let node = parent?;
                if let Some(located) = cache.schemas.get(&node.id()) {
                    break located.context.clone();
                }
                parent = node.parent();
            };
            let compiled = compile_subtree(&self.uri, document, node, context).ok()?;
            for (id, entry) in compiled.schemas {
                cache.schemas.entry(id).or_insert(entry);
            }
            for (uri, id) in compiled.resources {
                cache.resources.entry(uri).or_insert(id);
            }
        }
        Some(SchemaId {
            document,
            node: node.id(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_snapshot_keeps_answering_after_the_resolver_replaces_a_reference() {
        let mut resolver = crate::Resolver::new();
        let target = "https://example.invalid/value";
        resolver.add_schema(target, r#"{"type":"string"}"#).unwrap();
        let root = resolver
            .add_schema("https://example.invalid/root", r#"{"$ref":"value"}"#)
            .unwrap();
        let snapshot = resolver.schemas().snapshot();
        resolver
            .add_schema(target, r#"{"type":"integer"}"#)
            .unwrap();
        let doc = parse("42", Mode::Json);
        assert_eq!(crate::validate(&snapshot, root, &doc).len(), 1);
        assert!(crate::validate(resolver.schemas(), root, &doc).is_empty());
    }
}
