//! Safe Delete checks and workspace plans shared by the editor and fixtures.
use std::{
    collections::HashMap,
    path::Path,
    sync::{Arc, Mutex, atomic::AtomicBool},
};

use tempest_project::{DocumentKey, SearchRequest, read_bounded, search_project_with_overlay};
use tempest_syntax::removal::{Removal, text_occurrence};
use tempest_text::{Buffer, Change, SearchOptions};

use crate::state::{
    find_results::{Anchor, Occurrence, UsageValidity},
    find_usages::{UsageFile, classify},
    lsp::{Answer, UsageTarget, workspace_edit_offsets},
    refactor::{EditPlan, PlanError, Sources, resolve_bytes},
};

#[derive(Debug, PartialEq, Eq)]
pub enum UsageCheck {
    Found(usize),
    None,
    Unknown(String),
}

pub struct SymbolUsages {
    pub check: UsageCheck,
    pub files: Vec<UsageFile>,
}

pub fn symbol_usages(
    answer: Result<Answer, String>,
    key: &DocumentKey,
    buffer: &Buffer,
    removal: &Removal,
    root: &Path,
    overlays: &HashMap<DocumentKey, Buffer>,
) -> SymbolUsages {
    let checked = match answer {
        Ok(Answer::References { capped: true, .. }) => {
            Err("the references result was capped".into())
        }
        Ok(Answer::References { targets, .. }) => Ok(targets),
        Ok(_) => Err("the server did not return references for this declaration".into()),
        Err(reason) => Err(reason),
    };
    let unknown = |reason| SymbolUsages {
        check: UsageCheck::Unknown(reason),
        files: Vec::new(),
    };
    let targets = match checked {
        Ok(targets) => targets,
        Err(reason) => return unknown(reason),
    };
    let mut usages = Vec::new();
    for target in targets {
        if &target.key == key {
            let Some(mut ranges) =
                workspace_edit_offsets(buffer, target.encoding, std::iter::once(target.range))
            else {
                return unknown("a reference no longer matches the declaration file".into());
            };
            let range = ranges.pop().unwrap();
            let within = |outer: &std::ops::Range<usize>| {
                outer.start <= range.start && range.end <= outer.end
            };
            if within(&removal.name) || removal.exports.iter().any(within) {
                continue;
            }
        }
        usages.push(target);
    }
    if usages.is_empty() {
        return SymbolUsages {
            check: UsageCheck::None,
            files: Vec::new(),
        };
    }
    let root = match root.canonicalize() {
        Ok(root) => root,
        Err(error) => return unknown(error.to_string()),
    };
    let name = buffer.slice(removal.name.clone()).unwrap().to_string();
    let files = classify(usages, &name, overlays, &root, &AtomicBool::new(false));
    let count = files.iter().map(|file| file.usages.len()).sum();
    if count == 0 {
        return unknown("the returned references no longer match the source".into());
    }
    SymbolUsages {
        check: UsageCheck::Found(count),
        files,
    }
}

pub fn symbol_plan(
    key: &DocumentKey,
    version: Option<u64>,
    removal: &Removal,
    sources: &Sources,
    root: &Path,
) -> Result<EditPlan, PlanError> {
    let changes = std::iter::once(&removal.declaration)
        .chain(&removal.exports)
        .map(|range| Change::new(range.clone(), ""))
        .collect();
    resolve_bytes(key, version, changes, sources, root)
}

const SCRIPT_GLOBS: &[&str] = &[
    "*.ts", "*.tsx", "*.mts", "*.cts", "*.js", "*.jsx", "*.mjs", "*.cjs",
];
const MAX_SEARCH_FILE_BYTES: u64 = 16 * 1024 * 1024;

fn search_request(root: &Path, pattern: String, options: SearchOptions) -> SearchRequest {
    SearchRequest {
        root: root.to_owned(),
        pattern,
        options,
        include: SCRIPT_GLOBS.iter().map(|glob| (*glob).into()).collect(),
        exclude: Vec::new(),
        include_node_modules: false,
        replace_with: None,
    }
}

fn search_buffer(path: &Path, overlays: &HashMap<DocumentKey, Buffer>) -> Result<Buffer, String> {
    let key = DocumentKey::new(path).map_err(|error| error.to_string())?;
    if let Some(buffer) = overlays.get(&key) {
        return Ok(buffer.snapshot());
    }
    let bytes = read_bounded(path, MAX_SEARCH_FILE_BYTES).map_err(|error| error.to_string())?;
    let source = std::str::from_utf8(&bytes).map_err(|error| error.to_string())?;
    Ok(Buffer::new(source))
}

pub(crate) fn symbol_text_occurrences(
    root: &Path,
    symbol: &str,
    overlays: &HashMap<DocumentKey, Buffer>,
    cancelled: &AtomicBool,
) -> Result<Vec<UsageFile>, String> {
    let request = search_request(
        root,
        symbol.to_owned(),
        SearchOptions {
            whole_word: true,
            case_sensitive: true,
            regex: false,
        },
    );
    let files = Mutex::new(Vec::new());
    let result = search_project_with_overlay(
        &request,
        &|path| {
            overlays
                .get(&DocumentKey::new(root.join(path)).ok()?)
                .map(Buffer::snapshot)
        },
        cancelled,
        &|hits| {
            let path = root.join(&hits.path);
            let Ok(buffer) = search_buffer(&path, overlays) else {
                return;
            };
            let Some(tree) = crate::state::move_symbol::parse(&path, &buffer) else {
                return;
            };
            let usages = hits
                .matches
                .into_iter()
                .enumerate()
                .filter(|(_, hit)| text_occurrence(&tree, hit.range.clone()))
                .map(|(ordinal, hit)| Occurrence {
                    range: hit.range,
                    line: hit.line,
                    column: hit.column,
                    preview: hit.preview.into(),
                    preview_match: hit.preview_match,
                    matched: hit.matched.into(),
                    replacement: None,
                    truncated: hit.truncated,
                    kind: None,
                    anchor: Anchor {
                        line_hash: hit.line_hash,
                        ordinal,
                    },
                    usage_validity: UsageValidity::Current,
                })
                .collect::<Vec<_>>();
            if !usages.is_empty() {
                files.lock().unwrap().push(UsageFile {
                    path: Arc::from(path),
                    label: Arc::from(hits.path.to_string_lossy().as_ref()),
                    in_project: true,
                    usages,
                });
            }
        },
    )
    .map_err(|error| error.to_string())?;
    if result.cancelled || result.capped {
        return Err("the text search did not finish".into());
    }
    let mut files = files.into_inner().unwrap();
    files.sort_unstable_by(|left, right| left.path.cmp(&right.path));
    Ok(files)
}

/// A named parameter and the original signature used for its call-site rewrite.
pub struct ParameterRemoval {
    signature: tempest_syntax::call_sites::Signature,
    index: usize,
}

impl ParameterRemoval {
    pub fn find(path: &Path, before: &Buffer, removal: &Removal) -> Result<Self, String> {
        use tempest_syntax::call_sites::signature_at;
        let tree = crate::state::move_symbol::parse(path, before)
            .ok_or_else(|| "The parameter's signature could not be parsed.".to_owned())?;
        let signature =
            signature_at(&tree, before, removal.name.start).map_err(|error| error.to_string())?;
        let index = signature
            .parameters
            .iter()
            .position(|param| {
                param
                    .name
                    .as_ref()
                    .is_some_and(|name| name.range == removal.name)
            })
            .ok_or_else(|| "The parameter could not be identified.".to_owned())?;
        Ok(Self { signature, index })
    }

    pub fn callable(&self) -> &tempest_syntax::call_sites::Signature {
        &self.signature
    }

    pub fn plan(
        &self,
        target: (&DocumentKey, u64, &Buffer),
        references: Vec<UsageTarget>,
        implementations: Vec<crate::state::lsp::DefinitionTarget>,
        sources: &Sources,
        root: &Path,
    ) -> Result<EditPlan, String> {
        use crate::state::change_signature::{self, Form, Rewrite};

        let (key, version, before) = target;
        let path = key.path();
        let typescript = tempest_syntax::language_for_path(path)
            .is_some_and(|language| matches!(language.id, "typescript" | "tsx"));
        let mut form = Form::from_signature(&self.signature, before, typescript);
        form.rows.remove(self.index);
        change_signature::plan(
            Rewrite {
                path,
                version: Some(version),
                before,
                signature: &self.signature,
                form: &form,
            },
            references,
            implementations,
            sources,
            root,
        )
    }
}
